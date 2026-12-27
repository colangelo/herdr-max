//! A typed Esc that would stop a working agent by accident is held here,
//! before it is routed to any pane (fork issue 606). The timing is
//! `server::scrolled_esc`'s.

use super::*;
use crate::app::scrolled_view::ScrolledView;
use crate::config::ScrolledEscConfig;
use crate::detect::AgentState;
use crate::protocol::{ClientKeyKind, ClientPaneInputEvent, SemanticNotification};
use crate::server::scrolled_esc::{lone_esc, EscVerdict};

const NOTE_TITLE: &str = "not stopped: you were scrolled up";
const NOTE_BODY: &str = "Esc again to stop";

impl HeadlessServer {
    /// Whether this typed event is an Esc to hold back: it then goes to no
    /// pane, and the value says whether the pane's view changed.
    pub(super) fn hold_scrolled_esc(
        &mut self,
        client_id: u64,
        workspace_index: usize,
        pane_id: crate::layout::PaneId,
        public_pane_id: &str,
        event: &ClientPaneInputEvent,
        now: Instant,
    ) -> Option<bool> {
        let kind = lone_esc(event)?;
        let guard = &mut self.clients.get_mut(&client_id)?.scrolled_esc;
        if kind != ClientKeyKind::Press {
            return (guard.follow(pane_id, kind) != EscVerdict::Forward).then_some(false);
        }
        let mode = self.app.state.scrolled_esc;
        let terminal = self
            .app
            .state
            .workspaces
            .get(workspace_index)
            .and_then(|workspace| workspace.terminal_id(pane_id))
            .and_then(|terminal_id| self.app.state.terminals.get(terminal_id))
            .filter(|terminal| {
                mode != ScrolledEscConfig::Off
                    && (terminal.state == AgentState::Working
                        || terminal.state == AgentState::Idle && mode == ScrolledEscConfig::Jump)
                    && terminal.effective_agent_label().is_some()
            });
        let runtime = self.app.state.runtime_for_pane_in_workspace(
            &self.app.terminal_runtimes,
            workspace_index,
            pane_id,
        );
        let (Some(terminal), Some(runtime)) = (terminal, runtime) else {
            guard.press_sent(pane_id);
            return None;
        };
        // herdr's own scroll of the application is not the person's.
        let herdr_scrolls = self
            .pending_alt_screen_reads
            .iter()
            .any(|pending| pending.terminal_id == terminal.id)
            || self
                .pending_answer_scrolls
                .iter()
                .any(|pending| pending.terminal_id == terminal.id);
        let mut view = None;
        let verdict = guard.press(pane_id, now, || {
            if !herdr_scrolls {
                view = ScrolledView::of(terminal, runtime);
            }
            view.is_some()
        });
        match verdict {
            EscVerdict::Forward => return None,
            EscVerdict::Swallow => return Some(false),
            EscVerdict::Hold => {}
        }
        let before = runtime.scroll_metrics();
        if let Some(view) = view.filter(|_| mode == ScrolledEscConfig::Jump) {
            if let Err(err) = view.scroll_to_bottom(runtime) {
                warn!(client_id, terminal_id = %terminal.id, err = %err, "scroll to the bottom failed");
            }
        }
        let changed = runtime.scroll_metrics() != before;
        // Nothing was saved from a stop, and the jump shows by itself.
        if terminal.state == AgentState::Idle {
            return Some(changed);
        }
        self.send_to_client(
            client_id,
            ServerMessage::SemanticNotification(SemanticNotification::pane_note(
                NOTE_TITLE,
                NOTE_BODY,
                public_pane_id.to_owned(),
            )),
        );
        Some(changed)
    }
}
