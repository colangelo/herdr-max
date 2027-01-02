//! Keys typed right after a switch go to the pane it leads to, or nowhere (fork issue 682).

use std::time::{Duration, Instant};

use super::*;
use crate::api::schema::{Method, PaneTarget, ResponseResult, TabTarget, WorkspaceTarget};
use crate::input::{KeybindAction, KeybindMatch, TerminalKey};
use crossterm::event::{KeyEventKind, KeyModifiers};

type Answer = Result<ResponseResult, ClientShellEndpointError>;
const POPUP: &str = "terminal-popup";

/// Panes `a` and `b` in the tab `t1`, `c` in `t2`, `d` in the space `w2`; `a` is shown.
/// F9 is the next tab, F7 a popup command.
pub(super) struct Window {
    pub(super) state: ClientShellState,
    pub(super) asked: Vec<(String, Method)>,
}

impl Window {
    pub(super) fn new() -> Self {
        let config: Config = toml::from_str(
            "[ui]\nprompt_new_tab_name = false\n[keys]\nnext_tab = \"f9\"\nlast_pane = \"f8\"\nswitch_workspace = \"alt+1..9\"\nnew_tab = \"f6\"\nfocus_pane_right = \"f5\"\n[[keys.command]]\nkey = \"f7\"\ntype = \"popup\"\ncommand = \"popup-command\"\n",
        )
        .unwrap();
        let mut projected = snapshot();
        projected
            .commands
            .push(crate::protocol::ClientShellCommand {
                command_id: "popup-command".into(),
                binding_label: "f7".into(),
                binding_labels: vec!["f7".into()],
                action: crate::protocol::ClientShellCommandAction::Popup,
                description: None,
            });
        let (space, tab, pane) = (
            projected.workspaces[0].clone(),
            projected.tabs[0].clone(),
            projected.panes[0].clone(),
        );
        projected.workspaces = [("w1", "t1"), ("w2", "t3")]
            .map(|(id, active)| ClientShellWorkspace {
                workspace_id: id.into(),
                active_tab_id: active.into(),
                ..space.clone()
            })
            .into();
        projected.tabs = [("t1", "w1"), ("t2", "w1"), ("t3", "w2")]
            .map(|(id, space)| ClientShellTab {
                tab_id: id.into(),
                workspace_id: space.into(),
                ..tab.clone()
            })
            .into();
        projected.panes = PLACES
            .map(|(id, tab, space)| ClientShellPane {
                pane_id: id.into(),
                tab_id: tab.into(),
                workspace_id: space.into(),
                ..pane.clone()
            })
            .into();
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
        state.set_snapshot(Box::new(projected));
        let mut window = Self {
            state,
            asked: Vec::new(),
        };
        window.data_shows("a");
        window.picture();
        window
    }

    /// What `outcome` sends to panes, as `pane:text`, after noting what it asks.
    pub(super) fn take(&mut self, outcome: ClientShellInput) -> String {
        for action in outcome.actions {
            if let ClientShellAction::Endpoint { request, .. } = action {
                self.asked.push((request.id, request.method));
            }
        }
        let mut sent: Vec<(String, String)> = Vec::new();
        for request in outcome.requests {
            let (to, events) = match request {
                ClientMessage::ClientShellPaneInput { pane_id, events } => (pane_id, events),
                ClientMessage::ClientShellPopupInput {
                    terminal_id,
                    events,
                } => (terminal_id, events),
                _ => continue,
            };
            let text: String = events.iter().map(shown).collect();
            match sent.last_mut() {
                Some((last, before)) if *last == to => before.push_str(&text),
                _ => sent.push((to, text)),
            }
        }
        // The same pane id means another pane on another machine.
        let machine = if self.state.active_endpoint_id.is_local() {
            ""
        } else {
            "far/"
        };
        let sent = sent
            .iter()
            .map(|(to, text)| format!("{machine}{to}:{text}"));
        sent.collect::<Vec<_>>().join(" ")
    }

    pub(super) fn types(&mut self, bytes: &str) -> String {
        let outcome = self.state.handle_input_bytes(bytes.as_bytes());
        self.take(outcome)
    }

    pub(super) fn key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        kind: KeyEventKind,
    ) -> String {
        let key = TerminalKey::new(code, modifiers).with_kind(kind);
        let outcome = self.state.handle_raw_events(vec![RawInputEvent::Key(key)]);
        self.take(outcome)
    }

    pub(super) fn press(&mut self, code: KeyCode) -> String {
        self.key(code, KeyModifiers::NONE, KeyEventKind::Press)
    }

    pub(super) fn prefix(&mut self) {
        let (b, ctrl) = (KeyCode::Char('b'), KeyModifiers::CONTROL);
        assert_eq!(self.key(b, ctrl, KeyEventKind::Press), "");
    }

    pub(super) fn asks(&mut self, method: Method) {
        let mut outcome = ClientShellInput::default();
        self.state.push_endpoint_method(method, &mut outcome);
        self.take(outcome);
    }

    pub(super) fn clicks(&mut self, pane_id: &str) {
        self.asks(Method::PaneFocus(PaneTarget {
            pane_id: pane_id.into(),
        }));
    }

    /// The server's answer to the oldest request that has none.
    pub(super) fn answers(&mut self, answer: Answer) {
        let (id, _) = self.asked.remove(0);
        let (_, actions) = self.state.handle_endpoint_result("boot-1", &id, answer);
        self.take(ClientShellInput {
            actions,
            ..Default::default()
        });
    }

    pub(super) fn says_yes(&mut self) {
        self.answers(Ok(ResponseResult::Ok {}));
    }

    pub(super) fn refuses(&mut self) {
        self.answers(Err(ClientShellEndpointError {
            code: Some("pane_not_found".into()),
            message: "pane not found".into(),
        }));
    }

    pub(super) fn data_shows(&mut self, pane_id: &str) {
        let mut projected = self.state.snapshot.as_deref().unwrap().clone();
        let (_, tab, space) = PLACES.into_iter().find(|at| at.0 == pane_id).unwrap();
        projected.revision += 1;
        projected.focused_pane_id = Some(pane_id.into());
        projected.focused_tab_id = Some(tab.into());
        projected.focused_workspace_id = Some(space.into());
        for pane in &mut projected.panes {
            pane.focused = pane.pane_id == pane_id;
        }
        for tab in &mut projected.tabs {
            tab.focused = Some(&tab.tab_id) == projected.focused_tab_id.as_ref();
        }
        for space in &mut projected.workspaces {
            space.focused = Some(&space.workspace_id) == projected.focused_workspace_id.as_ref();
        }
        self.state.set_snapshot(Box::new(projected));
    }

    /// The picture that belongs to the last data.
    pub(super) fn picture(&mut self) {
        self.picture_with(surface());
    }

    pub(super) fn picture_with(&mut self, mut surface: PaneSurfaceFrame) {
        let data = self.state.snapshot.as_deref().unwrap();
        surface.projection_revision = data.revision;
        surface.surface_revision = self
            .state
            .pane_surface
            .as_ref()
            .map_or(1, |surface| surface.surface_revision + 1);
        surface.panes[0].pane_id = data.focused_pane_id.clone().unwrap();
        self.state.set_pane_surface(surface);
    }

    pub(super) fn arrives_at(&mut self, pane_id: &str) -> String {
        self.says_yes();
        self.data_shows(pane_id);
        self.picture();
        self.settles()
    }

    pub(super) fn settles(&mut self) -> String {
        self.settles_after(Duration::ZERO)
    }

    pub(super) fn settles_after(&mut self, later: Duration) -> String {
        self.settles_while(MachineChange::Over, later)
    }

    pub(super) fn settles_while(&mut self, change: MachineChange, later: Duration) -> String {
        let outcomes = self.state.settle_switch(change, Instant::now() + later);
        let sent = outcomes.into_iter().map(|outcome| self.take(outcome));
        let mut sent = sent.filter(|sent| !sent.is_empty()).collect::<Vec<_>>();
        // Neighbours for one pane read as one text.
        sent.dedup_by(|next, before| {
            let (to, text) = next.split_once(':').unwrap();
            let same = before.split_once(':').unwrap().0 == to;
            if same {
                before.push_str(text);
            }
            same
        });
        sent.join(" ")
    }

    /// The title and the words of the notice on screen, which goes away.
    pub(super) fn notice(&mut self) -> Option<String> {
        let notice = self.state.visible_endpoint_notice.take()?;
        Some(format!("{}: {}", notice.title, notice.body))
    }

    pub(super) fn says_keys_not_sent(&mut self) {
        let notice = self.notice().expect("a notice");
        assert!(notice.starts_with("Keys not sent: "), "{notice}");
    }
}

pub(super) const PLACES: [(&str, &str, &str); 4] = [
    ("a", "t1", "w1"),
    ("b", "t1", "w1"),
    ("c", "t2", "w1"),
    ("d", "t3", "w2"),
];

fn shown(event: &ClientPaneInputEvent) -> String {
    use crate::protocol::{ClientKeyCode, ClientKeyKind};
    match event {
        ClientPaneInputEvent::TextCommit(text) => text.clone(),
        ClientPaneInputEvent::Paste(text) => format!("[{text}]"),
        ClientPaneInputEvent::Key { code, kind, .. } => {
            let name = match code {
                ClientKeyCode::Char(ch) => ch.to_string(),
                ClientKeyCode::Enter => "⏎".into(),
                _ => "?".into(),
            };
            match kind {
                ClientKeyKind::Press => name,
                ClientKeyKind::Repeat => format!("{name}+"),
                ClientKeyKind::Release => format!("{name}^"),
            }
        }
        ClientPaneInputEvent::Mouse { .. } => "mouse".into(),
    }
}

fn focus_methods() -> [(Method, &'static str); 3] {
    [
        (
            Method::PaneFocus(PaneTarget {
                pane_id: "b".into(),
            }),
            "b",
        ),
        (
            Method::TabFocus(TabTarget {
                tab_id: "t2".into(),
            }),
            "c",
        ),
        (
            Method::WorkspaceFocus(WorkspaceTarget {
                workspace_id: "w2".into(),
            }),
            "d",
        ),
    ]
}

#[test]
fn text_and_enter_go_to_the_pane_tab_or_space_that_was_asked_for() {
    for (method, pane) in focus_methods() {
        let mut window = Window::new();
        window.asks(method);
        assert_eq!(
            window.types("make\r"),
            "",
            "{pane}: nothing to the old pane"
        );
        assert_eq!(window.settles(), "", "{pane}: no answer yet");
        assert_eq!(window.arrives_at(pane), format!("{pane}:make⏎"));
        assert_eq!(window.types("x"), format!("{pane}:x"), "and it goes on");
        assert_eq!(window.notice(), None);
    }
}

#[test]
fn the_keys_for_a_tab_and_the_last_pane_hold_too() {
    let mut window = Window::new();
    window.press(KeyCode::F(9));
    assert_eq!(window.types("one\r"), "");
    assert_eq!(window.arrives_at("c"), "c:one⏎");
    window.press(KeyCode::F(8));
    assert_eq!(window.types("two\r"), "");
    assert_eq!(window.arrives_at("a"), "a:two⏎");
}

#[test]
fn a_pane_that_the_server_makes_gets_the_text() {
    let mut window = Window::new();
    let mut outcome = ClientShellInput::default();
    let split = KeybindMatch::Action(KeybindAction::SplitVertical);
    window.state.record_binding(split, &mut outcome);
    window.take(outcome);
    assert_eq!(window.types("ls\r"), "");
    let ResponseResult::PaneInfo { mut pane } = pane_scroll_result(0, 0, 1) else {
        unreachable!()
    };
    pane.pane_id = "b".into();
    window.answers(Ok(ResponseResult::PaneInfo { pane }));
    window.data_shows("b");
    window.picture();
    assert_eq!(window.settles(), "b:ls⏎");
}

/// What the server says to a pane by direction from `a`. None: there is none on that side.
fn went(to: Option<&str>) -> Answer {
    let focus = serde_json::json!({
        "changed": to.is_some(),
        "source_pane_id": "a",
        "focused_pane_id": to,
        "layout": {
            "workspace_id": "w1", "tab_id": "t1", "zoomed": false, "focused_pane_id": "a",
            "area": {"x": 0, "y": 0, "width": 80, "height": 24}, "panes": [], "splits": [],
        },
    });
    Ok(ResponseResult::PaneFocusDirection {
        focus: serde_json::from_value(focus).unwrap(),
    })
}

#[test]
fn the_pane_on_one_side_gets_the_text() {
    let mut window = Window::new();
    window.press(KeyCode::F(5));
    assert!(matches!(window.asked[0].1, Method::PaneFocusDirection(_)));
    assert_eq!(window.types("one\r"), "");
    window.answers(went(Some("b")));
    assert_eq!(window.settles(), "");
    window.data_shows("b");
    window.picture();
    assert_eq!(window.settles(), "b:one⏎");

    // Nothing on that side: the pane on screen is the right one.
    let mut window = Window::new();
    window.press(KeyCode::F(5));
    assert_eq!(window.types("two\r"), "");
    window.answers(went(None));
    assert_eq!(window.settles(), "a:two⏎");
}

#[test]
fn a_new_tab_gets_the_text() {
    let mut window = Window::new();
    window.press(KeyCode::F(6));
    assert!(matches!(&window.asked[0].1, Method::TabCreate(tab) if tab.focus));
    assert_eq!(window.types("ls\r"), "");
    let ResponseResult::PaneInfo {
        pane: mut root_pane,
    } = pane_scroll_result(0, 0, 1)
    else {
        unreachable!()
    };
    root_pane.pane_id = "c".into();
    let tab = serde_json::json!({
        "tab_id": "t2", "workspace_id": "w1", "number": 2, "label": "", "focused": true,
        "pane_count": 1, "agent_status": "unknown",
    });
    let tab = serde_json::from_value(tab).unwrap();
    window.answers(Ok(ResponseResult::TabCreated { tab, root_pane }));
    window.data_shows("c");
    window.picture();
    assert_eq!(window.settles(), "c:ls⏎");
}

#[test]
fn a_shortcut_among_the_keys_waits_its_turn() {
    let mut window = Window::new();
    window.clicks("b");
    assert_eq!(window.types("one\r"), "");
    window.press(KeyCode::F(9));
    assert_eq!(window.types("two\r"), "");
    assert_eq!(window.asked.len(), 1, "the next tab is not asked for yet");

    assert_eq!(window.arrives_at("b"), "b:one⏎");
    assert!(matches!(&window.asked[0].1, Method::TabFocus(tab) if tab.tab_id == "t2"));
    assert_eq!(window.arrives_at("c"), "c:two⏎");
    assert_eq!(window.notice(), None);

    // Two of them: the second counts from where the first one leads.
    window.clicks("a");
    assert_eq!(window.types("x"), "");
    window.press(KeyCode::F(9));
    window.press(KeyCode::F(9));
    assert_eq!(window.types("y"), "");
    assert_eq!(window.arrives_at("a"), "a:x");
    assert_eq!(window.asked.len(), 1);
    assert_eq!(window.arrives_at("c"), "");
    assert!(matches!(&window.asked[0].1, Method::TabFocus(tab) if tab.tab_id == "t1"));
    assert_eq!(window.arrives_at("a"), "a:y");
}

/// Herdr's shortcuts for a pane, a tab or a space (fork issue 720).
#[test]
fn a_shortcut_for_this_pane_waits_for_the_switch() {
    let mut window = Window::new();
    window.clicks("b");
    window.prefix();
    assert!(
        window.state.mode == ClientShellMode::Prefix,
        "shown at once"
    );
    window.press(KeyCode::Char('v'));
    assert_eq!(
        window.types("ls\r"),
        "",
        "for the pane that the split makes"
    );
    assert_eq!(window.asked.len(), 1, "the split is not asked for yet");
    assert_eq!(window.arrives_at("b"), "");
    let split = &window.asked[0].1;
    assert!(
        matches!(split, Method::PaneSplit(at) if at.target_pane_id.as_deref() == Some("b")),
        "{split:?}"
    );
    assert!(window.state.mode == ClientShellMode::Terminal);
    assert_eq!(window.notice(), None);

    // The prefix key twice is one of them for the pane.
    let mut window = Window::new();
    window.clicks("b");
    window.prefix();
    window.prefix();
    assert_eq!(window.types("x"), "");
    assert_eq!(window.arrives_at("b"), "b:bx");
    assert!(window.state.mode == ClientShellMode::Terminal);
}

#[test]
fn a_shortcut_that_counts_counts_from_where_the_switch_leads() {
    let mut window = Window::new();
    window.press(KeyCode::F(9));
    window.press(KeyCode::F(9));
    assert_eq!(window.asked.len(), 1);
    assert_eq!(window.arrives_at("c"), "");
    assert!(matches!(&window.asked[0].1, Method::TabFocus(tab) if tab.tab_id == "t1"));
    assert_eq!(window.arrives_at("a"), "");
    assert_eq!(window.notice(), None);
}

#[test]
fn a_command_of_the_person_gets_the_pane_of_the_switch() {
    let mut window = Window::new();
    window.clicks("b");
    window.press(KeyCode::F(7));
    assert_eq!(window.asked.len(), 1);
    assert_eq!(window.arrives_at("b"), "");
    let command = &window.asked[0].1;
    assert!(
        matches!(command, Method::CommandInvoke(at) if at.pane_id.as_deref() == Some("b")),
        "{command:?}"
    );
}

/// The key, and what it asks the server for in the space `w2`, whose only pane is `d`.
const CLOSES: [(char, &str); 3] = [('x', "d"), ('X', "t3"), ('D', "w2")];

fn closes(window: &Window) -> Vec<&str> {
    let asked = window.asked.iter().filter_map(|(_, method)| match method {
        Method::PaneClose(at) => Some(at.pane_id.as_str()),
        Method::TabClose(at) => Some(at.tab_id.as_str()),
        Method::WorkspaceClose(at) => Some(at.workspace_id.as_str()),
        _ => None,
    });
    asked.collect()
}

fn goes_to_d_and_closes(key: char) -> Window {
    let mut window = Window::new();
    window.asks(Method::WorkspaceFocus(WorkspaceTarget {
        workspace_id: "w2".into(),
    }));
    window.prefix();
    window.press(KeyCode::Char(key));
    assert!(window.state.overlay.is_none() && closes(&window).is_empty());
    window
}

#[test]
fn a_close_is_for_the_place_that_the_switch_leads_to() {
    for (key, id) in CLOSES {
        let mut window = goes_to_d_and_closes(key);
        assert_eq!(window.arrives_at("d"), "");
        let Some(ClientShellOverlay::ConfirmClose(question)) = &window.state.overlay else {
            panic!("{key}: the question before the last pane of a space goes");
        };
        assert_eq!(question.workspace_id, "w2", "{key}");
        let tab = question.tab_target.as_ref().map(|at| &*at.tab_id);
        assert_eq!(tab, (key != 'D').then_some("t3"), "{key}");
        assert!(closes(&window).is_empty(), "{key}");

        let mut window = goes_to_d_and_closes(key);
        window.state.config.confirm_close = false;
        assert_eq!(window.arrives_at("d"), "");
        assert_eq!(closes(&window), [id]);
    }
}

#[test]
fn a_close_goes_with_a_switch_that_fails() {
    for (key, _) in CLOSES {
        for late in [false, true] {
            let mut window = goes_to_d_and_closes(key);
            window.state.config.confirm_close = false;
            if late {
                assert_eq!(window.settles_after(Duration::from_millis(2100)), "");
            } else {
                window.refuses();
                assert_eq!(window.settles(), "");
            }
            window.says_keys_not_sent();
            assert!(closes(&window).is_empty() && window.state.overlay.is_none());
            // The next key is no second half of the prefix key.
            assert!(window.state.mode == ClientShellMode::Terminal);
        }
    }
}

#[test]
fn a_shortcut_that_is_held_down_does_not_queue() {
    // The press that began the switch, and one that waits for it.
    for waits in [false, true] {
        let mut window = Window::new();
        if waits {
            window.clicks("b");
        }
        let (f9, plain) = (KeyCode::F(9), KeyModifiers::NONE);
        window.key(f9, plain, KeyEventKind::Press);
        for _ in 0..300 {
            assert_eq!(window.key(f9, plain, KeyEventKind::Repeat), "");
        }
        if waits {
            assert_eq!(window.arrives_at("b"), "");
        }
        assert_eq!(window.asked.len(), 1, "one step");
        // Still down when it gets there: one more.
        assert_eq!(window.arrives_at("c"), "");
        assert!(!window.state.switch_under_way());
        window.key(f9, plain, KeyEventKind::Repeat);
        assert_eq!(window.asked.len(), 1);
        window.key(f9, plain, KeyEventKind::Release);
        assert_eq!(window.arrives_at("a"), "");
        assert!(window.asked.is_empty(), "the key is up");
        assert_eq!(window.notice(), None);
    }
}

/// After a move by the prefix key its letter alone moves again for a while (`repeat_time_ms`).
#[test]
fn a_move_that_waits_is_no_text_when_its_time_is_over() {
    let mut window = Window::new();
    window.state.config.repeat_time = Duration::from_millis(200);
    window.prefix();
    window.press(KeyCode::Char('h'));
    assert_eq!(window.types("h"), "");
    std::thread::sleep(Duration::from_millis(250));
    window.state.tick_repeat_window(Instant::now());
    assert_eq!(window.asked.len(), 1);
    window.answers(went(None));
    assert_eq!(window.settles(), "");
    assert!(matches!(
        &window.asked[..],
        [(_, Method::PaneFocusDirection(_))]
    ));
    assert_eq!(window.notice(), None);

    // Dropped with the switch: the next letter is text again.
    assert_eq!(window.types("h"), "");
    window.refuses();
    assert_eq!(window.settles(), "");
    window.says_keys_not_sent();
    assert_eq!(window.types("h"), "a:h");
}

#[test]
fn the_two_seconds_are_of_each_key_and_not_of_the_line() {
    let mut window = Window::new();
    window.press(KeyCode::F(9));
    window.press(KeyCode::F(9));
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(window.types("x"), "");
    // The older key goes, and the text waits for its switch.
    assert_eq!(window.arrives_at("c"), "");
    assert_eq!(window.settles_after(Duration::from_secs(1)), "");
    assert_eq!(window.notice(), None);
    assert_eq!(window.arrives_at("a"), "a:x");

    // Text that waited behind a key gets no new time when that key goes.
    window.press(KeyCode::F(9));
    window.press(KeyCode::F(9));
    assert_eq!(window.types("x"), "");
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(window.arrives_at("c"), "");
    assert_eq!(window.notice(), None);
    assert_eq!(window.settles_after(Duration::from_secs(1)), "");
    window.says_keys_not_sent();
    assert_eq!(window.arrives_at("a"), "");
}

#[test]
fn a_jump_to_a_fixed_place_takes_the_place_of_the_switch() {
    let mut window = Window::new();
    window.clicks("b");
    window.key(KeyCode::Char('2'), KeyModifiers::ALT, KeyEventKind::Press);
    assert_eq!(window.asked.len(), 2, "at once");
    assert_eq!(window.types("x"), "");
    assert_eq!(window.arrives_at("b"), "");
    assert_eq!(window.arrives_at("d"), "d:x");
}

#[test]
fn back_to_the_pane_on_screen_counts_its_own_answer() {
    let mut window = Window::new();
    window.clicks("b");
    window.clicks("a");
    assert_eq!(window.types("x"), "");
    // The data still shows `a`, from before both.
    assert_eq!(window.settles(), "");
    window.says_yes();
    window.data_shows("b");
    window.picture();
    assert_eq!(window.settles(), "", "on its way");
    assert_eq!(window.arrives_at("a"), "a:x");
}

#[test]
fn a_second_click_on_the_same_pane_keeps_the_text() {
    let mut window = Window::new();
    window.clicks("b");
    assert_eq!(window.types("x"), "");
    window.clicks("b");
    assert_eq!(window.types("y"), "");
    assert_eq!(window.arrives_at("b"), "b:xy");
    window.says_yes();
    assert_eq!(window.notice(), None);
}

#[test]
fn a_click_on_a_third_pane_drops_the_text_and_says_so() {
    let mut window = Window::new();
    window.clicks("b");
    assert_eq!(window.types("rm\r"), "");
    window.clicks("d");
    window.says_keys_not_sent();
    assert_eq!(window.types("new"), "");
    assert_eq!(window.arrives_at("b"), "");
    assert_eq!(window.arrives_at("d"), "d:new");
}

#[test]
fn a_refused_switch_drops_the_text_and_says_so_each_time() {
    let mut window = Window::new();
    for _ in 0..2 {
        window.clicks("b");
        assert_eq!(window.types("rm\r"), "");
        window.refuses();
        assert_eq!(window.settles(), "");
        window.says_keys_not_sent();
        assert!(!window.state.switch_under_way());
    }
    assert_eq!(window.types("x"), "a:x", "the pane that is shown");
}

#[test]
fn a_switch_without_an_answer_ends_the_text_after_two_seconds_and_the_old_pane_gets_nothing() {
    let mut window = Window::new();
    window.clicks("b");
    assert_eq!(window.types("git comm"), "");
    assert_eq!(window.settles_after(Duration::from_secs(1)), "");
    assert_eq!(window.notice(), None);
    assert_eq!(window.settles_after(Duration::from_millis(2100)), "");
    window.says_keys_not_sent();
    // The rest of the same text must not arrive alone.
    assert_eq!(window.types("it\r"), "");
    window.says_keys_not_sent();
    assert_eq!(window.arrives_at("b"), "");
    assert_eq!(window.types("x"), "b:x");
}

#[test]
fn a_request_that_ends_frees_the_window() {
    for end in 0..3 {
        let mut window = Window::new();
        window.clicks("b");
        assert_eq!(window.types("x"), "");
        let id = window.asked[0].0.clone();
        match end {
            0 => {
                window.state.cancel_endpoint_request(&id);
            }
            1 => window.state.pending_requests.clear(),
            _ => {
                let mut projected = window.state.snapshot.as_deref().unwrap().clone();
                projected.boot_id = "boot-2".into();
                window.state.set_snapshot(Box::new(projected));
                window.says_yes();
            }
        }
        window.settles_after(Duration::from_secs(3));
        window.says_keys_not_sent();
        assert!(!window.state.switch_under_way(), "{end}");
    }
}

#[test]
fn herdrs_own_keys_work_while_nothing_is_held() {
    let mut window = Window::new();
    window.clicks("b");
    window.key(
        KeyCode::Char('b'),
        KeyModifiers::CONTROL,
        KeyEventKind::Press,
    );
    window.press(KeyCode::Char('?'));
    assert!(matches!(
        window.state.overlay,
        Some(ClientShellOverlay::Help(_))
    ));
}

#[test]
fn a_paste_arrives_whole_or_not_at_all() {
    let paste = |text: &str| format!("\x1b[200~{text}\x1b[201~");
    let mut window = Window::new();
    window.clicks("b");
    assert_eq!(window.types(&paste("two words")), "");
    assert_eq!(window.types("\r"), "");
    assert_eq!(window.arrives_at("b"), "b:[two words]⏎");

    window.clicks("a");
    assert_eq!(window.types("x"), "");
    let huge = RawInputEvent::Paste("y".repeat(1024 * 1024));
    let outcome = window.state.handle_raw_events(vec![huge]);
    assert_eq!(window.take(outcome), "");
    let notice = window.notice().unwrap();
    assert!(notice.starts_with("Keys not sent: ") && !notice.contains("yy"));
    assert_eq!(window.types("z"), "");
    assert_eq!(window.arrives_at("a"), "");
}

#[test]
fn more_than_can_be_kept_is_dropped_whole() {
    let mut window = Window::new();
    window.clicks("b");
    for _ in 0..300 {
        assert_eq!(window.types("x"), "");
    }
    window.says_keys_not_sent();
    assert_eq!(window.arrives_at("b"), "");
}

#[test]
fn a_release_goes_where_its_press_went() {
    let mut window = Window::new();
    let plain = KeyModifiers::NONE;
    assert_eq!(window.press(KeyCode::Char('j')), "a:j");
    window.clicks("b");
    let j = KeyCode::Char('j');
    assert_eq!(
        window.key(j, plain, KeyEventKind::Repeat),
        "",
        "no more of it"
    );
    assert_eq!(window.press(KeyCode::Char('k')), "");
    assert_eq!(window.key(j, plain, KeyEventKind::Repeat), "");
    assert_eq!(
        window.key(j, plain, KeyEventKind::Release),
        "a:j^",
        "at once"
    );
    let k = KeyCode::Char('k');
    assert_eq!(window.key(k, plain, KeyEventKind::Release), "");
    assert_eq!(window.arrives_at("b"), "b:kk^");
}

#[test]
fn the_end_of_a_look_at_number_0_is_never_held() {
    use crate::client::shell::zero_peek::{PeekWhile, ZeroPeek};
    let mut window = Window::new();
    let space = |id: &str| {
        (
            crate::client::endpoint::ClientEndpointId::Local,
            id.to_owned(),
        )
    };
    let (o, alt) = (KeyCode::Char('o'), KeyModifiers::ALT);
    let pressed = TerminalKey::new(o, alt);
    window.asks(Method::WorkspaceFocus(WorkspaceTarget {
        workspace_id: "w2".into(),
    }));
    window.state.zero_peek = Some(ZeroPeek::Showing {
        from: space("w1"),
        zero: space("w2"),
        lasts: PeekWhile::KeyDown {
            since: Instant::now() - Duration::from_secs(1),
            key: Some(crate::input::InputLeaseKey::new(0, &pressed)),
        },
    });
    // A key would end the look by itself.
    assert_eq!(window.types("\x1b[200~x\x1b[201~"), "");
    window.key(o, alt, KeyEventKind::Release);
    assert!(window.state.zero_peek.is_none(), "it ended at once");
    window.says_keys_not_sent();
    assert_eq!(window.types("y"), "");
    assert_eq!(window.arrives_at("d"), "");
    assert_eq!(window.arrives_at("a"), "a:y");
}

#[test]
fn the_pane_that_has_the_focus_is_no_switch() {
    let mut window = Window::new();
    window.clicks("a");
    assert!(!window.state.switch_under_way());
    assert_eq!(window.types("x"), "a:x");
}

#[test]
fn a_switch_in_another_window_holds_nothing_here() {
    let mut window = Window::new();
    window.data_shows("b");
    assert!(!window.state.switch_under_way());
    assert_eq!(window.types("x"), "b:x");
}

#[test]
fn the_keys_wait_for_the_picture_of_the_pane() {
    let mut window = Window::new();
    window.clicks("b");
    assert_eq!(window.types("x"), "");
    window.says_yes();
    window.data_shows("b");
    assert_eq!(window.settles(), "", "no picture of it yet");
    window.picture();
    assert_eq!(window.settles(), "b:x");
}

#[test]
fn copy_mode_of_the_pane_that_is_left_gets_none_of_the_keys() {
    let mut window = Window::new();
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 10,
        viewport_rows: 2,
    });
    window.picture_with(surface);
    window.state.compose(106, 20).expect("frame");
    assert!(window
        .state
        .enter_copy_mode(&mut ClientShellInput::default()));
    window.clicks("b");
    assert_eq!(window.types("q"), "");
    assert!(window.state.copy_mode.is_some());
    assert_eq!(window.arrives_at("b"), "b:q");
}

#[test]
fn clicks_and_the_wheel_are_not_held() {
    let mut window = Window::new();
    window.clicks("b");
    for kind in [MouseEventKind::ScrollDown, MouseEventKind::Moved] {
        let mouse = RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind,
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });
        window.state.handle_raw_events(vec![mouse]);
    }
    assert_eq!(window.arrives_at("b"), "");
}

// ---- the popup

fn popup_opens(window: &mut Window) -> String {
    window.picture_with(surface_with_popup());
    window.settles()
}

#[test]
fn text_after_the_popup_key_goes_into_the_popup_and_after_the_second_press_under_it() {
    let mut window = Window::new();
    assert_eq!(window.press(KeyCode::F(7)), "");
    assert_eq!(window.types("top\r"), "");
    window.says_yes();
    assert_eq!(window.settles(), "");
    assert_eq!(popup_opens(&mut window), format!("{POPUP}:top⏎"));

    // Its own key closes it.
    let mut projected = window.state.snapshot.as_deref().unwrap().clone();
    projected.popup_command_id = Some("popup-command".into());
    projected.revision += 1;
    window.state.set_snapshot(Box::new(projected));
    popup_opens(&mut window);
    assert_eq!(window.press(KeyCode::F(7)), "");
    assert_eq!(window.types("ls\r"), "");
    window.says_yes();
    window.picture();
    assert_eq!(window.settles(), "a:ls⏎");
}

#[test]
fn the_popup_key_held_down_is_no_text() {
    let mut window = Window::new();
    let (f7, plain) = (KeyCode::F(7), KeyModifiers::NONE);
    window.press(f7);
    for _ in 0..3 {
        assert_eq!(window.key(f7, plain, KeyEventKind::Repeat), "");
    }
    assert_eq!(window.settles_after(Duration::from_millis(2100)), "");
    assert_eq!(window.notice(), None, "nothing was typed");
    window.says_yes();
    assert_eq!(popup_opens(&mut window), "");
    assert_eq!(window.key(f7, plain, KeyEventKind::Release), "");
    assert_eq!(window.types("x"), format!("{POPUP}:x"));
}

#[test]
fn a_popup_that_does_not_open_gives_the_text_to_nobody() {
    // Refused.
    let mut window = Window::new();
    window.press(KeyCode::F(7));
    assert_eq!(window.types("x"), "");
    window.refuses();
    assert_eq!(window.settles(), "");
    window.says_keys_not_sent();

    // Opened and ended between two pictures.
    window.press(KeyCode::F(7));
    assert_eq!(window.types("x"), "");
    window.says_yes();
    let later = Duration::from_millis(1100);
    window.state.tick_popup_pending(Instant::now() + later);
    assert_eq!(window.settles_after(later), "");
    window.says_keys_not_sent();
    assert_eq!(window.types("y"), "a:y");
}
