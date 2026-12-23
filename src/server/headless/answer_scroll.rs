//! Starting and polling `pane.scroll_to_last_answer` runs (fork issue 325).

use super::*;
use crate::server::answer_scroll::{error_response, PendingAnswerScroll};

impl HeadlessServer {
    /// Validates the target and starts the scroll; every refusal answers at
    /// once and sends nothing to the pane.
    pub(super) fn start_answer_scroll(&mut self, msg: api::ApiRequestMessage) {
        let api::schema::Method::PaneScrollToLastAnswer(target) = &msg.request.method else {
            return;
        };
        let id = msg.request.id.clone();
        let refuse = |code: &str, message: &str| {
            let _ = msg.respond_to.send(error_response(&id, code, message));
        };
        let Ok(resolved) = self.app.resolve_terminal_target(&target.pane_id) else {
            return refuse("pane_not_found", "pane not found");
        };
        let Some(terminal) = self.app.state.terminals.get(resolved.terminal_id.as_str()) else {
            return refuse("pane_not_found", "pane not found");
        };
        let Some(anchor) = terminal
            .effective_known_agent()
            .and_then(crate::detect::manifest::answer_anchor)
        else {
            return refuse(
                "answer_anchor_unavailable",
                "this pane runs no agent whose manifest says where an answer starts",
            );
        };
        if terminal.state == crate::detect::AgentState::Blocked {
            return refuse(
                "agent_blocked",
                "the agent is waiting on a dialog, which would take the scroll keys",
            );
        }
        let terminal_id = terminal.id.clone();
        let busy = self
            .terminal_attach_owners
            .contains_key(terminal_id.as_str())
            || self
                .pending_alt_screen_reads
                .iter()
                .any(|pending| pending.terminal_id == terminal_id)
            || self
                .pending_answer_scrolls
                .iter()
                .any(|pending| pending.terminal_id == terminal_id);
        if busy {
            return refuse(
                "answer_scroll_busy",
                "another scroll, history read or direct attach is using this pane",
            );
        }
        let Some(runtime) = self.app.terminal_runtimes.get(&terminal_id) else {
            return refuse("pane_not_found", "pane not found");
        };
        if !runtime.alternate_screen_active() {
            return refuse(
                "answer_anchor_unavailable",
                "the pane's application does not own the alternate screen",
            );
        }
        match PendingAnswerScroll::start(
            terminal_id,
            id.clone(),
            msg.respond_to.clone(),
            anchor,
            runtime,
            Instant::now(),
        ) {
            Ok(pending) => self.pending_answer_scrolls.push(pending),
            Err((respond_to, response)) => {
                let _ = respond_to.send(response);
            }
        }
    }

    pub(super) fn poll_pending_answer_scrolls(&mut self, now: Instant) {
        let pending = std::mem::take(&mut self.pending_answer_scrolls);
        for scroll in pending {
            let terminal = self.app.state.terminals.get(&scroll.terminal_id);
            if terminal.is_some_and(|terminal| terminal.state == crate::detect::AgentState::Blocked)
            {
                scroll.abort("the agent opened a dialog");
                continue;
            }
            if self
                .terminal_attach_owners
                .contains_key(scroll.terminal_id.as_str())
            {
                scroll.abort("a direct attach took the pane");
                continue;
            }
            let runtime =
                terminal.and_then(|terminal| self.app.terminal_runtimes.get(&terminal.id));
            if let Some(scroll) = scroll.poll(runtime, now) {
                self.pending_answer_scrolls.push(scroll);
            }
        }
    }

    pub(super) fn answer_scroll_pending_for(&self, terminal_id: &str) -> bool {
        self.pending_answer_scrolls
            .iter()
            .any(|pending| pending.terminal_id.as_str() == terminal_id)
    }
}
