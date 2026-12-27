//! A typed Esc in a scrolled-up pane whose agent works (fork issue 606).

use super::sync_input::{drain, fixture};
use super::*;
use crate::config::ScrolledEscConfig;
use crate::detect::{Agent, AgentState};
use crate::protocol::{ClientKeyCode, ClientKeyKind, ClientPaneInputEvent};

const CLIENT: u64 = 41;

struct Typed {
    server: HeadlessServer,
    panes: [crate::layout::PaneId; 3],
    receivers: Vec<mpsc::Receiver<Bytes>>,
    messages: std::sync::mpsc::Receiver<Vec<u8>>,
    start: Instant,
}

impl Typed {
    /// Three panes; the first has scrollback, is scrolled up by five lines
    /// and runs a working agent.
    fn new() -> Self {
        let (mut server, panes, mut receivers) = fixture();
        let (writer, messages, _frames) = test_client_writer();
        server.clients.get_mut(&CLIENT).unwrap().writer = Some(writer);
        let lines: String = (0..100).map(|line| format!("line {line}\r\n")).collect();
        let (runtime, receiver) =
            crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
                80,
                24,
                1_000_000,
                lines.as_bytes(),
                16,
            );
        runtime.scroll_up(5);
        receivers[0] = receiver;
        let terminal_id = server.app.state.workspaces[0]
            .terminal_id(panes[0])
            .unwrap()
            .clone();
        if let Some(old) = server.app.terminal_runtimes.insert(terminal_id, runtime) {
            old.shutdown();
        }
        let mut typed = Self {
            server,
            panes,
            receivers,
            messages,
            start: Instant::now(),
        };
        typed.set_agent(Some(Agent::Codex), AgentState::Working);
        typed
    }

    fn set_agent(&mut self, agent: Option<Agent>, state: AgentState) {
        let terminal_id = self.server.app.state.workspaces[0]
            .terminal_id(self.panes[0])
            .unwrap()
            .clone();
        let terminal = self
            .server
            .app
            .state
            .terminals
            .get_mut(&terminal_id)
            .unwrap();
        terminal.detected_agent = agent;
        terminal.state = state;
    }

    fn runtime(&self) -> &crate::terminal::TerminalRuntime {
        self.server
            .app
            .state
            .runtime_for_pane_in_workspace(&self.server.app.terminal_runtimes, 0, self.panes[0])
            .unwrap()
    }

    fn offset(&self) -> usize {
        self.runtime().scroll_metrics().unwrap().offset_from_bottom
    }

    /// Types into the first pane `ms` after the start; what reached it.
    fn send(&mut self, ms: u64, event: ClientPaneInputEvent) -> Vec<u8> {
        let pane_id = self.server.app.public_pane_id(0, self.panes[0]).unwrap();
        self.server.route_synced_pane_input_at(
            CLIENT,
            pane_id,
            vec![event],
            self.start + Duration::from_millis(ms),
        );
        drain(&mut self.receivers[0])
    }

    /// The next note sent to the client within `wait`. The test writer hands
    /// messages over on its own thread, so a note takes a moment to arrive.
    fn note_within(&self, wait: Duration) -> Option<protocol::SemanticNotification> {
        let end = Instant::now() + wait;
        while let Ok(message) = self
            .messages
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            if let ServerMessage::SemanticNotification(note) = read_server_message(message) {
                return Some(note);
            }
        }
        None
    }

    fn assert_note(&self) -> protocol::SemanticNotification {
        self.note_within(Duration::from_secs(5)).expect("a note")
    }

    fn assert_no_note(&self) {
        assert_eq!(self.note_within(Duration::from_millis(30)), None);
    }

    fn finish(mut self) {
        shutdown_test_runtimes(&mut self.server);
    }
}

fn esc(kind: ClientKeyKind) -> ClientPaneInputEvent {
    ClientPaneInputEvent::Key {
        code: ClientKeyCode::Esc,
        modifiers: 0,
        kind,
        repeat_count: 1,
        shifted_codepoint: None,
        generated_text: None,
        tracks_release: true,
        physical_key_id: None,
        windows_record: None,
    }
}

fn press() -> ClientPaneInputEvent {
    esc(ClientKeyKind::Press)
}

#[tokio::test]
async fn esc_reaches_a_scrolled_working_pane_only_the_second_time() {
    let mut typed = Typed::new();
    let pane_id = typed.server.app.public_pane_id(0, typed.panes[0]).unwrap();

    assert!(typed.send(0, press()).is_empty());
    let note = typed.assert_note();
    assert!(note.is_pane_note());
    assert_eq!(note.pane_id.as_deref(), Some(pane_id.as_str()));

    for ms in [200, 600, 999] {
        assert!(typed.send(ms, press()).is_empty(), "{ms} ms");
    }
    typed.assert_no_note();
    assert_eq!(typed.send(1000, press()), b"\x1b");
    typed.finish();
}

#[tokio::test]
async fn jump_takes_the_view_down_note_leaves_it_and_off_changes_nothing() {
    let mut jump = Typed::new();
    assert!(jump.send(0, press()).is_empty());
    assert_eq!(jump.offset(), 0);
    assert!(
        jump.send(500, press()).is_empty(),
        "at the bottom now, and still inside the first second"
    );
    jump.finish();

    let mut note = Typed::new();
    note.server.app.state.scrolled_esc = ScrolledEscConfig::Note;
    assert!(note.send(0, press()).is_empty());
    assert_eq!(note.offset(), 5);
    assert_eq!(
        note.send(1000, press()),
        b"\x1b",
        "sent although the view is still scrolled up"
    );
    note.finish();

    let mut off = Typed::new();
    off.server.app.state.scrolled_esc = ScrolledEscConfig::Off;
    assert_eq!(off.send(0, press()), b"\x1b");
    off.assert_no_note();
    off.finish();
}

#[tokio::test]
async fn an_idle_agent_is_taken_to_the_bottom_without_a_note() {
    let mut typed = Typed::new();
    typed.set_agent(Some(Agent::Codex), AgentState::Idle);
    assert!(typed.send(0, press()).is_empty());
    assert_eq!(typed.offset(), 0);
    assert!(typed.send(500, press()).is_empty());
    typed.assert_no_note();
    assert_eq!(typed.send(1000, press()), b"\x1b");
    typed.finish();

    for mode in [ScrolledEscConfig::Note, ScrolledEscConfig::Off] {
        let mut typed = Typed::new();
        typed.set_agent(Some(Agent::Codex), AgentState::Idle);
        typed.server.app.state.scrolled_esc = mode;
        assert_eq!(typed.send(0, press()), b"\x1b", "{mode:?}");
        typed.finish();
    }
}

#[tokio::test]
async fn a_blocked_agent_and_a_plain_shell_get_their_esc() {
    for (agent, state) in [
        (Some(Agent::Codex), AgentState::Blocked),
        (None, AgentState::Working),
    ] {
        let mut typed = Typed::new();
        typed.set_agent(agent, state);
        assert_eq!(typed.send(0, press()), b"\x1b", "{agent:?} {state:?}");
        typed.finish();
    }

    let mut at_bottom = Typed::new();
    at_bottom.runtime().scroll_reset();
    assert_eq!(at_bottom.send(0, press()), b"\x1b");
    at_bottom.finish();

    let mut dialog = Typed::new();
    assert!(dialog.send(0, press()).is_empty());
    dialog.set_agent(Some(Agent::Codex), AgentState::Blocked);
    assert_eq!(
        dialog.send(300, press()),
        b"\x1b",
        "a dialog that opened after the held Esc closes at once"
    );
    dialog.finish();
}

#[tokio::test]
async fn only_a_lone_esc_key_is_held() {
    let mut alt = press();
    if let ClientPaneInputEvent::Key { modifiers, .. } = &mut alt {
        *modifiers = crossterm::event::KeyModifiers::ALT.bits();
    }
    let mut letter = press();
    if let ClientPaneInputEvent::Key { code, .. } = &mut letter {
        *code = ClientKeyCode::Char('x');
    }
    for event in [
        alt,
        letter,
        ClientPaneInputEvent::TextCommit("\x1b".into()),
        ClientPaneInputEvent::Paste("\x1b".into()),
    ] {
        let mut typed = Typed::new();
        assert!(!typed.send(0, event.clone()).is_empty(), "{event:?}");
        typed.assert_no_note();
        typed.finish();
    }
}

#[tokio::test]
async fn a_held_press_swallows_its_repeat_and_release() {
    let mut typed = Typed::new();
    typed.runtime().test_process_pty_bytes(b"\x1b[>11u");
    assert!(typed.send(0, press()).is_empty());
    assert!(typed.send(1500, esc(ClientKeyKind::Repeat)).is_empty());
    assert!(typed.send(1600, esc(ClientKeyKind::Release)).is_empty());
    assert_eq!(typed.send(1700, press()), b"\x1b[27u");
    assert_eq!(
        typed.send(1800, esc(ClientKeyKind::Release)),
        b"\x1b[27;1:3u"
    );
    typed.finish();
}

#[tokio::test]
async fn a_held_esc_reaches_no_synchronized_peer() {
    let mut typed = Typed::new();
    typed.server.app.state.workspaces[0].tabs[0].set_sync(true);
    assert!(typed.send(0, press()).is_empty());
    assert!(drain(&mut typed.receivers[1]).is_empty());
    assert!(drain(&mut typed.receivers[2]).is_empty());
    assert_eq!(typed.send(1000, press()), b"\x1b");
    assert_eq!(drain(&mut typed.receivers[1]), b"\x1b");
    assert_eq!(drain(&mut typed.receivers[2]), b"\x1b");
    typed.finish();
}

/// Agents without a marker in their manifest are known by their button.
#[tokio::test]
async fn an_agent_with_a_known_button_gets_its_bottom_key_instead_of_esc() {
    let mut agents = 0;
    for (agent, button) in crate::detect::scrolled_view::buttons_for_test() {
        agents += 1;
        let mut typed = Typed::new();
        typed.set_agent(Some(agent), AgentState::Working);
        typed.runtime().test_process_pty_bytes(b"\x1b[?1049h");
        let bottom_key = typed
            .runtime()
            .encode_application_scroll(crate::api::schema::PaneApplicationScrollIntent::CtrlEnd, 1)
            .unwrap();
        typed
            .runtime()
            .test_process_pty_bytes(format!("\x1b[2J\x1b[Htext\r\n  {button}\r\n\r\n>").as_bytes());
        assert_eq!(typed.send(0, press()), bottom_key, "{agent:?}");
        typed.assert_note();
        typed
            .runtime()
            .test_process_pty_bytes(b"\x1b[2J\x1b[Htext\r\n\r\n>");
        assert_eq!(typed.send(1000, press()), b"\x1b", "{agent:?}");
        typed.finish();
    }
    assert!(agents > 0);
}

/// A made-up fullscreen app; its marker comes from a test manifest.
#[tokio::test]
async fn a_scrolled_fullscreen_agent_gets_its_bottom_key_instead_of_esc() {
    let _guard = crate::config::test_config_env_lock().lock().unwrap();
    let old_config = std::env::var_os("XDG_CONFIG_HOME");
    let dir = std::env::temp_dir().join(format!("herdr-scrolled-esc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("XDG_CONFIG_HOME", &dir);
    let manifests = crate::config::config_dir().join("agent-detection");
    std::fs::create_dir_all(&manifests).unwrap();
    std::fs::write(
        manifests.join("codex.toml"),
        r#"
id = "codex"

[[rules]]
id = "test"
state = "idle"
contains = ["ready"]

[answer_anchor]
prompt_line_regex = ['^> \S']
answer_line_regex = ['^\* ']
bottom = "ctrl_end"
scrolled_line_regex = ['more below$']
"#,
    )
    .unwrap();
    crate::detect::manifest::reload_manifests();

    let screen =
        |row: &str| format!("\x1b[2J\x1b[H> asked\r\n{row}\r\n────\r\n>\r\n────").into_bytes();
    let mut typed = Typed::new();
    typed.runtime().test_process_pty_bytes(b"\x1b[?1049h");
    let bottom_key = typed
        .runtime()
        .encode_application_scroll(crate::api::schema::PaneApplicationScrollIntent::CtrlEnd, 1)
        .unwrap();
    typed.runtime().test_process_pty_bytes(&screen("* answer"));
    assert_eq!(typed.send(0, press()), b"\x1b", "at its bottom");
    typed
        .runtime()
        .test_process_pty_bytes(&screen("* answer    more below\r\n"));
    assert_eq!(typed.send(10, press()), bottom_key);
    typed.assert_note();
    typed.runtime().test_process_pty_bytes(&screen("* answer"));
    assert!(typed.send(500, press()).is_empty());
    assert_eq!(typed.send(1010, press()), b"\x1b");
    typed.finish();

    match old_config {
        Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
        None => std::env::remove_var("XDG_CONFIG_HOME"),
    }
    crate::detect::manifest::reload_manifests();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Fork issue 626: who asks for the bottom gets it without a known button.
#[tokio::test]
async fn scroll_to_bottom_reaches_an_agent_whose_button_is_not_recognised() {
    for (state, reaches) in [
        (AgentState::Idle, true),
        (AgentState::Working, true),
        (AgentState::Blocked, false),
    ] {
        let mut typed = Typed::new();
        typed.set_agent(Some(Agent::Claude), state);
        typed
            .runtime()
            .test_process_pty_bytes(b"\x1b[?1049h\x1b[2J\x1b[Htext\r\n  a new button\r\n\r\n>");
        let bottom_key = typed
            .runtime()
            .encode_application_scroll(crate::api::schema::PaneApplicationScrollIntent::CtrlEnd, 1)
            .unwrap();
        let pane_id = typed.server.app.public_pane_id(0, typed.panes[0]).unwrap();
        let response = typed.server.app.handle_api_request(api::schema::Request {
            id: "bottom".into(),
            method: api::schema::Method::PaneScrollToBottom(api::schema::PaneTarget { pane_id }),
        });
        assert!(response.contains("\"was_scrolled_up\":false"), "{response}");
        let expected = if reaches { bottom_key } else { Vec::new() };
        assert_eq!(drain(&mut typed.receivers[0]), expected, "{state:?}");
        typed.finish();
    }
}
