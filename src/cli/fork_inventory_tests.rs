//! Characterization of the fork CLI at f3fb2099, before the shared-contract port.
//! The thread-local seam runs real dispatchers/parsers without a server or env mutation.

use std::cell::RefCell;

use serde_json::{json, Value};

use crate::api::schema::Request;

thread_local! {
    static REQUESTS: RefCell<Option<Vec<Value>>> = const { RefCell::new(None) };
    static RESULT: RefCell<Value> = RefCell::new(json!({"ok": true}));
    /// Whole responses to give first, oldest first, before the default result.
    static QUEUED: RefCell<std::collections::VecDeque<Value>> =
        const { RefCell::new(std::collections::VecDeque::new()) };
}

pub(super) fn capture_request(request: &Request) -> Option<Value> {
    REQUESTS.with_borrow_mut(|requests| {
        let requests = requests.as_mut()?;
        requests.push(serde_json::to_value(&request.method).expect("serialize captured method"));
        if let Some(queued) = QUEUED.with_borrow_mut(|queued| queued.pop_front()) {
            return Some(queued);
        }
        Some(json!({"id": request.id, "result": RESULT.with_borrow(Clone::clone)}))
    })
}

pub(super) struct Capture;

impl Capture {
    pub(super) fn begin() -> Self {
        REQUESTS.with_borrow_mut(|requests| {
            assert!(requests.is_none(), "nested CLI request capture");
            *requests = Some(Vec::new());
        });
        Self
    }

    pub(super) fn respond_with(&self, result: Value) {
        RESULT.with_borrow_mut(|current| *current = result);
    }

    /// Answer the next unanswered request with this whole response.
    pub(super) fn queue_response(&self, response: Value) {
        QUEUED.with_borrow_mut(|queued| queued.push_back(response));
    }

    /// What every request after the queued ones is answered with.
    pub(super) fn set_default(&self, result: Value) {
        self.respond_with(result);
    }

    pub(super) fn take(&self) -> Vec<Value> {
        REQUESTS
            .with_borrow_mut(|requests| std::mem::take(requests.as_mut().expect("capture active")))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        REQUESTS.with_borrow_mut(|requests| *requests = None);
        RESULT.with_borrow_mut(|result| *result = json!({"ok": true}));
        QUEUED.with_borrow_mut(std::collections::VecDeque::clear);
    }
}

#[test]
fn fork_cli_requests_stay_at_the_pre_port_baseline() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fork_inventory.json")).expect("valid inventory");
    assert!(
        cases.len() >= 60,
        "inventory must retain all baseline cases"
    );
    let capture = Capture::begin();
    for case in cases {
        let argv: Vec<String> = case["argv"]
            .as_array()
            .expect("argv array")
            .iter()
            .map(|arg| arg.as_str().expect("argv string").to_owned())
            .collect();
        let result = super::maybe_run(&argv).expect("CLI handler must not need a socket");
        assert!(
            matches!(result, super::CommandOutcome::Handled(0)),
            "{argv:?}"
        );
        let requests = capture.take();
        assert_eq!(json!(requests), case["requests"], "{argv:?}");
    }
}

/// Fork issue 528: `herdr workspace appearance` with no flag is a usage
/// error and sends nothing.
#[test]
fn workspace_appearance_without_a_flag_sends_nothing() {
    let capture = Capture::begin();
    let argv: Vec<String> = ["herdr", "workspace", "appearance", "w1"]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
    let result = super::maybe_run(&argv).expect("CLI handler must not need a socket");
    assert!(
        matches!(result, super::CommandOutcome::Handled(code) if code != 0),
        "a usage error exits non-zero"
    );
    assert!(capture.take().is_empty());
}

#[test]
fn fork_methods_are_in_the_operations_table() {
    use crate::api::schema::Method;
    for name in [
        "agent.message",
        "agent.pin",
        "agent.unpin",
        "ask.answer_task",
        "ask.list",
        "client.list",
        "issue.list",
        "layout.apply_preset",
        "layout.balance",
        "layout.set_preset",
        "notification.clear",
        "notification.list",
        "notification.mark_seen",
        "notification.mark_seen_many",
        "pane.clear_scrollback",
        "pane.mark_seen",
        "pane.orphan.adopt",
        "pane.orphan.end",
        "pane.orphan.list",
        "pane.redraw",
        "pane.report_hint",
        "pane.respawn",
        "pane.respawn_agent",
        "pane.respawn_if_idle",
        "pane.scroll_application",
        "pane.scroll_to_bottom",
        "pane.sync",
        "pane.sync_pair",
        "plugin.popup.close",
        "popup.close_hidden",
        "tab.sync",
        "task.add",
        "task.bind",
        "task.conflicts",
        "task.done",
        "task.drop",
        "task.list",
        "task.migrate_todos",
        "task.reopen",
        "task.resolve_conflict",
        "task.show",
        "task.update",
        "task.write_status",
        "todo.add",
        "todo.clear",
        "todo.list",
        "todo.remove",
        "todo.update",
        "workspace.pin",
        "workspace.save_appearance",
        "workspace.set_appearance",
        "workspace.unpin",
    ] {
        assert!(
            Method::OPERATIONS
                .iter()
                .any(|operation| operation.name == name),
            "{name}"
        );
    }
}
