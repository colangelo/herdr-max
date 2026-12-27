//! A typed Esc that would stop a working agent by accident is held here,
//! before it is routed to any pane (fork issue 606). The timing is
//! `server::scrolled_esc`'s.

use super::*;
use crate::api::schema::PaneApplicationScrollIntent;
use crate::config::ScrolledEscConfig;
use crate::protocol::{ClientKeyKind, ClientPaneInputEvent, SemanticNotification};
use crate::server::scrolled_esc::{lone_esc, EscVerdict};
use crate::terminal::{TerminalRuntime, TerminalState};

const NOTE_TITLE: &str = "not stopped: you were scrolled up";
const NOTE_BODY: &str = "Esc again to stop";

/// Who has the pane's view scrolled up.
#[derive(Clone, Copy)]
enum ScrolledView {
    /// herdr's own scrollback.
    Herdr,
    /// The application, with the key that takes it to its bottom.
    Application(PaneApplicationScrollIntent),
}

/// Reads the pane's screen, unless herdr itself has the view scrolled up.
fn scrolled_view(terminal: &TerminalState, runtime: &TerminalRuntime) -> Option<ScrolledView> {
    if runtime
        .scroll_metrics()
        .is_some_and(|metrics| metrics.offset_from_bottom > 0)
    {
        return Some(ScrolledView::Herdr);
    }
    if !runtime.alternate_screen_active() {
        return None;
    }
    let agent = terminal.effective_known_agent()?;
    let screen = runtime.detection_text();
    crate::detect::manifest::answer_anchor(agent)
        .filter(|anchor| anchor.shows_scrolled_up(&screen))
        .map(|anchor| anchor.bottom_intent())
        .or_else(|| crate::detect::scrolled_view::bottom_key(agent, &screen))
        .map(ScrolledView::Application)
}

fn scroll_to_bottom(runtime: &TerminalRuntime, view: ScrolledView) -> Result<(), String> {
    match view {
        ScrolledView::Herdr => runtime.scroll_reset(),
        ScrolledView::Application(intent) => {
            let bytes = runtime
                .encode_application_scroll(intent, 1)
                .filter(|bytes| !bytes.is_empty())
                .ok_or_else(|| "the application takes no scroll input".to_string())?;
            runtime
                .try_send_bytes(Bytes::from(bytes))
                .map_err(|err| err.to_string())?;
        }
    }
    Ok(())
}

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
                    && terminal.state == crate::detect::AgentState::Working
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
                view = scrolled_view(terminal, runtime);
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
            if let Err(err) = scroll_to_bottom(runtime, view) {
                warn!(client_id, terminal_id = %terminal.id, err = %err, "scroll to the bottom failed");
            }
        }
        let changed = runtime.scroll_metrics() != before;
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
