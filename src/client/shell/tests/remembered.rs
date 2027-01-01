//! A window that starts while a machine does not answer (`ui.ghosts`, fork issue
//! 630).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::ghosts::{
    config, dim, lab, lit, status_of, target, text, Window, COLS, LAB, MERGED, PER_HOST, PRIORITY,
    ROWS, SPACES,
};
use super::*;
use crate::client::shell::ghosts::{HOLD, SINK};
use crate::config::{GhostsConfig, WorkspaceSortConfig};
use crate::input::KeybindAction;

const HOUR: Duration = Duration::from_secs(3600);
const WRITE: Duration = Duration::from_secs(30);

/// A folder of one test, with the two files of a window in it.
struct Files(PathBuf);

impl Files {
    fn new(name: &str) -> Self {
        let dir = format!("herdr-remembered-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the test folder");
        Self(dir)
    }

    fn machines(&self) -> PathBuf {
        self.0.join("local-1.machines.json")
    }

    fn text(&self) -> Option<String> {
        std::fs::read_to_string(self.machines()).ok()
    }

    fn write(&self, text: &str) {
        std::fs::write(self.machines(), text).expect("write");
    }

    /// The entry of `Lab`.
    fn lab(&self) -> serde_json::Value {
        let file: serde_json::Value =
            serde_json::from_str(&self.text().expect("file")).expect("json");
        file["machines"][format!("ssh:{}", "a".repeat(32))].clone()
    }

    /// A window that has just started. `Lab` has not answered it.
    fn window(&self, config: &Config) -> Window {
        let config = ClientShellConfig::from_config(config);
        let mut window = Window::start(config.with_preferences_path(self.0.join("local-1.json")));
        window.draw();
        window
    }

    /// Leaves the file of a window that saw `snapshot` of `Lab` at `at`.
    fn seen(&self, config: &Config, snapshot: ClientShellSnapshot, at: SystemTime) {
        let mut window = self.window(config);
        window.state.tick_remembered(window.now, at);
        window.back(snapshot);
        pass(&mut window, WRITE, at);
        assert!(self.text().is_some());
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Lets time pass as the client loop does. It is `wall` then.
fn pass(window: &mut Window, time: Duration, wall: SystemTime) -> bool {
    window.now += time;
    window.state.tick_remembered(window.now, wall);
    window.state.tick_ghosts(window.now)
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_790_000_000 + seconds)
}

#[test]
fn a_silent_machine_shows_what_the_last_window_knew() {
    let order = [
        "reviewer", "writer", "asker", "builder", "waiter", "resting", "painter",
    ];
    for grouping in [PER_HOST, MERGED] {
        let files = Files::new(&format!("silent-{grouping:?}"));
        let config = config(grouping, SPACES);
        files.seen(&config, lab("boot-2", &LAB), at(0));

        // As without a file until it is clear that the machine does not answer.
        let start = at(3 * 3600);
        let mut plain = Window::start(ClientShellConfig::from_config(&config));
        let mut window = files.window(&config);
        window.now = plain.now;
        assert!(!pass(&mut window, Duration::ZERO, start));
        assert!(window.draw() == plain.draw());
        for window in [&mut window, &mut plain] {
            window.status(ClientEndpointStatus::Reconnecting);
        }
        let last = HOLD - Duration::from_millis(1);
        assert!(!pass(&mut window, last, start));
        assert!(window.draw() == plain.draw());

        assert!(pass(&mut window, Duration::from_millis(1), start));
        assert_eq!(window.agent_names(), order);
        let mut spaces = window.space_names();
        assert_eq!(spaces.len(), order.len());
        spaces.sort();
        assert!(spaces.contains(&"resting".to_owned()));
        let frame = window.draw();
        for name in ["asker", "builder", "waiter", "resting"] {
            let row = text(&frame, window.agent(name));
            assert!(row.ends_with(" away 3h"), "{row}");
            assert!(dim(&frame, window.agent(name)), "{row}");
            assert!(dim(&frame, window.space(name)), "{name}");
        }
        assert_eq!(
            window.machine_row().as_deref().map(str::trim_end),
            Some(" ▾ Lab (4)                ◐ away 3h"),
        );
        assert!(!pass(&mut window, 59 * Duration::from_secs(60), start));
        assert!(pass(&mut window, Duration::from_secs(60), start));
        assert!(window
            .machine_row()
            .is_some_and(|row| row.contains("away 4h")));

        // The switcher of a narrow window has no ghosts.
        let narrow = |window: &mut Window| {
            window.state.compose(44, ROWS).expect("frame");
            window.state.compose(44, ROWS).expect("frame").frame
        };
        assert!(narrow(&mut window) == narrow(&mut plain));
        // Nor has a window with the setting off after a reload.
        let mut off = super::ghosts::config(grouping, SPACES);
        off.ui.ghosts = GhostsConfig::Off;
        for window in [&mut window, &mut plain] {
            window.state.config.apply_live_config(&off, &[], &[]);
            window.state.refresh_ghosts(window.now);
            window.state.compose(COLS, ROWS).expect("frame");
        }
        assert!(window.draw() == plain.draw());
        assert_eq!(window.state.ghost_deadline, None);
    }
}

#[test]
fn remembered_rows_are_below_the_others_under_a_priority_order() {
    let files = Files::new("priority");
    let mut config = config(MERGED, PRIORITY);
    config.ui.workspace_sort = WorkspaceSortConfig::Priority;
    let mut now = lab("boot-2", &LAB);
    let facts = now.resource_facts.as_mut().expect("facts");
    facts.pane_pins = Some([("resting".to_owned(), 1)].into_iter().collect());
    files.seen(&config, now, at(0));
    // Seen 20 s before the start: at 60 s in all they go down.
    let mut window = files.window(&config);
    pass(&mut window, Duration::ZERO, at(20));
    pass(&mut window, HOLD, at(30));
    assert_eq!(window.agent_names()[0], "resting", "pinned");
    assert!(pass(&mut window, SINK - HOLD - 2 * HOLD, at(60)));
    let last = ["asker", "waiter", "builder", "resting"];
    assert_eq!(window.agent_names()[3..], last);
    assert_eq!(window.space_names()[3..], last);
}

#[test]
fn nothing_but_the_rows_takes_it_for_the_machine() {
    let files = Files::new("rows-only");
    let config = config(MERGED, SPACES);
    files.seen(&config, lab("boot-2", &LAB), at(0));
    let mut window = files.window(&config);
    pass(&mut window, Duration::ZERO, at(60));
    pass(&mut window, HOLD, at(70));
    window.draw();
    let id = window.lab.clone();
    assert!(!window.state.endpoint_has_snapshot(&id));
    assert!(!window.state.endpoint_is_online(&id));
    assert_eq!(window.state.endpoint_boot_id(&id), None);
    assert!(window.state.endpoint_input_target(&id).is_none());
    assert!(!window.state.activate_endpoint_projection(&id));
    // Also not when the link is up and nothing came yet.
    window.status(ClientEndpointStatus::Online);
    assert!(!window.state.endpoint_is_online(&id));
    assert!(window.agent_names().contains(&"asker".to_owned()));
    window.status(ClientEndpointStatus::Reconnecting);

    // Keys pass them by.
    assert_eq!(
        target(&mut window, KeybindAction::FocusAgent(2)).as_deref(),
        Some("painter")
    );
    for _ in 0..8 {
        let next = target(&mut window, KeybindAction::NextAgent);
        assert!(["reviewer", "painter"].contains(&next.as_deref().unwrap_or("none")));
    }
    // A click asks the machine to connect, and does nothing else.
    window.draw();
    for rect in [window.agent("builder"), window.space("builder")] {
        window.status(ClientEndpointStatus::Reconnecting);
        let mut actions = Vec::new();
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            let mouse = crossterm::event::MouseEvent {
                kind,
                column: rect.x + 4,
                row: rect.y,
                modifiers: KeyModifiers::NONE,
            };
            let event = crate::raw_input::RawInputEvent::Mouse(mouse);
            actions.extend(window.state.handle_raw_events(vec![event]).actions);
        }
        assert!(actions.is_empty());
        assert_eq!(window.state.take_machine_retries(), vec![id.clone()]);
        // The click took the time of the computer, not that of this test.
        pass(&mut window, Duration::ZERO, at(70));
        assert!(window.agent_names().contains(&"builder".to_owned()));
    }
}

#[test]
fn a_machine_that_answers_is_as_after_a_loss() {
    let files = Files::new("answers");
    let config = config(PER_HOST, SPACES);
    files.seen(&config, lab("boot-2", &LAB), at(0));
    let now = [
        ("asker", AgentStatus::Blocked, 1),
        ("builder", AgentStatus::Idle, 7),
    ];
    // Within the first seconds nothing was a ghost, so nothing returns.
    let mut window = files.window(&config);
    pass(&mut window, Duration::ZERO, at(3600));
    window.back(lab("boot-2", &now));
    assert_eq!(status_of(&window, "builder"), AgentStatus::Idle);
    let frame = window.draw();
    assert!(!lit(&window, &frame, window.agent("asker")));
    pass(&mut window, HOLD, at(3610));
    assert_eq!(window.state.ghost_deadline, None);
    assert!(window.draw() == frame);

    let mut window = files.window(&config);
    pass(&mut window, Duration::ZERO, at(3600));
    pass(&mut window, HOLD, at(3610));
    assert_eq!(window.agent_names().len(), 7);
    window.back(lab("boot-2", &now));
    // Its turn ended while nobody could see it.
    assert_eq!(status_of(&window, "builder"), AgentStatus::Done);
    let frame = window.draw();
    for name in ["asker", "builder"] {
        assert!(lit(&window, &frame, window.agent(name)), "{name}");
        assert!(!dim(&frame, window.agent(name)), "{name}");
    }
    let names = ["reviewer", "writer", "asker", "builder", "painter"];
    assert_eq!(window.agent_names(), names);
    // From here a loss is one like any other.
    window.lose();
    pass(&mut window, HOLD, at(3700));
    assert!(window
        .machine_row()
        .is_some_and(|row| row.ends_with(" away")));
}

#[test]
fn the_file_holds_names_and_nothing_a_program_printed() {
    let files = Files::new("content");
    let config = config(PER_HOST, SPACES);
    let mut snapshot = lab("boot-2", &LAB);
    let secret = || Some("SECRET".to_owned());
    for agent in &mut snapshot.agents {
        agent.title = secret();
        agent.display_agent = secret();
        agent.terminal_title = secret();
        agent.terminal_title_stripped = secret();
        agent.tokens = vec![("SECRET".into(), "SECRET".into())];
        agent.state_labels = vec![("idle".into(), "SECRET".into())];
    }
    for space in &mut snapshot.workspaces {
        space.tokens = vec![("SECRET".into(), "SECRET".into())];
        space.new_workspace_cwd = "SECRET".into();
    }
    snapshot.agents[0].name = Some("re\u{1b}[31mviewer\u{202e}\n".into());
    snapshot.agents[1].name = Some("x".repeat(5000));
    snapshot.agents[2].pane_id = "wait\u{7}er".into();
    // Without a name of its own an agent goes by its title.
    snapshot.agents[3].name = secret();
    files.seen(&config, snapshot, at(0));
    let file = files.text().expect("file");
    assert!(!file.contains("SECRET"), "{file}");
    let agents = files.lab()["members"]["agents"].clone();
    let agents = agents.as_array().expect("agents");
    assert_eq!(agents.len(), 3, "an id with a control byte is no id");
    assert_eq!(agents[0]["name"], "re[31mviewer");
    assert_eq!(agents[1]["name"].as_str().map(str::len), Some(120));
    assert_eq!(agents[2]["folder"], "/work/resting");
    assert_eq!(agents[2]["name"], serde_json::Value::Null);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(files.machines()).expect("file");
        assert_eq!(mode.permissions().mode() & 0o777, 0o600);
    }

    // Somebody else's file is not trusted either.
    let file = file.replace("re[31mviewer", "re\\u001b[31mviewer\\u0000");
    files.write(&file.replace("/work/resting", "/work\\u0007/resting"));
    let mut window = files.window(&config);
    pass(&mut window, Duration::ZERO, at(60));
    pass(&mut window, HOLD, at(60));
    let frame = window.draw();
    let row = text(&frame, window.agent("asker"));
    assert!(row.contains("re[31mviewer"), "{row}");
}

#[test]
fn the_file_is_written_rarely_and_only_with_news() {
    let files = Files::new("rarely");
    let config = config(PER_HOST, SPACES);
    let mut window = files.window(&config);
    pass(&mut window, Duration::ZERO, at(0));
    window.back(lab("boot-2", &LAB));
    pass(&mut window, WRITE - Duration::from_millis(1), at(29));
    assert_eq!(files.text(), None);
    pass(&mut window, Duration::from_millis(1), at(30));
    assert_eq!(files.lab()["last_seen"], 1_790_000_030);

    // Whether it writes shows by a file that is not there.
    let writes = |window: &mut Window, time, wall| {
        let _ = std::fs::remove_file(files.machines());
        pass(window, time, wall);
        files.text().is_some()
    };
    assert!(!writes(&mut window, WRITE, at(60)));
    assert!(!writes(&mut window, HOUR, at(3660)));
    let mut next = lab("boot-2", &LAB);
    next.revision += 1;
    next.agents[1].agent_status = AgentStatus::Idle;
    next.agents[1].state_change_seq = 9;
    window.back(next);
    assert!(!writes(&mut window, WRITE / 2, at(3675)));
    assert!(writes(&mut window, WRITE / 2, at(3690)));
    assert_eq!(files.lab()["members"]["agents"][1]["state"], "done");

    // Then once for a loss, with the time of that.
    window.now += Duration::from_secs(1);
    window.lose();
    pass(&mut window, Duration::from_secs(1), at(3692));
    assert!(writes(&mut window, WRITE, at(9000)));
    assert_eq!(files.lab()["last_seen"], 1_790_003_691);
    assert!(!writes(&mut window, WRITE, at(9030)));

    // A window that closes says that the machine was there until now.
    window.status(ClientEndpointStatus::Online);
    let _ = std::fs::remove_file(files.machines());
    window.state.close_member_file();
    let seen = files.lab()["last_seen"].as_u64().expect("time");
    assert!(seen > 1_790_009_030 || SystemTime::now() < at(9030));
    let _ = std::fs::remove_file(files.machines());
    window.status(ClientEndpointStatus::Disabled);
    window.state.close_member_file();
    assert_eq!(files.lab(), serde_json::Value::Null, "no longer in use");
}

#[test]
fn a_file_that_cannot_be_read_is_none_and_a_newer_one_is_left_alone() {
    let files = Files::new("broken");
    let config = config(PER_HOST, SPACES);
    files.seen(&config, lab("boot-2", &LAB), at(0));
    let good = files.text().expect("file");
    let cut = &good[..good.len() / 2];
    let other = good.replace("\"version\": 1", "\"version\": 0");
    assert_ne!(other, good);
    for text in [cut, "", "[]", "{\"version\": 1}", &other] {
        files.write(text);
        let mut window = files.window(&config);
        pass(&mut window, Duration::ZERO, at(60));
        pass(&mut window, HOLD, at(70));
        assert_eq!(window.agent_names().len(), 3, "{text}");
        window.back(lab("boot-2", &LAB));
        pass(&mut window, WRITE, at(100));
        assert!(files.lab().is_object(), "{text}");
    }

    for newer in [
        good.replace("\"version\": 1", "\"version\": 2"),
        "{\"version\": 2, \"other\": [1]}".to_owned(),
    ] {
        // Also one that appears while the window is open.
        for before in [newer.as_str(), good.as_str()] {
            files.write(before);
            let mut window = files.window(&config);
            pass(&mut window, Duration::ZERO, at(60));
            files.write(&newer);
            pass(&mut window, HOLD, at(70));
            assert_eq!(window.agent_names().len() == 3, before == newer);
            window.back(lab("boot-3", &LAB[..2]));
            pass(&mut window, WRITE, at(100));
            window.state.close_member_file();
            assert_eq!(files.text().as_ref(), Some(&newer));
        }
    }
}

#[test]
fn with_the_setting_off_there_is_no_file() {
    let files = Files::new("off");
    let on = config(PER_HOST, SPACES);
    let mut off = config(PER_HOST, SPACES);
    off.ui.ghosts = GhostsConfig::Off;
    let use_it = |config: &Config| {
        let mut window = files.window(config);
        pass(&mut window, Duration::ZERO, at(0));
        window.back(lab("boot-2", &LAB));
        pass(&mut window, WRITE, at(30));
        window.state.close_member_file();
    };
    use_it(&off);
    assert_eq!(files.text(), None);
    use_it(&on);
    let mut window = files.window(&off);
    pass(&mut window, Duration::ZERO, at(60));
    pass(&mut window, HOLD, at(70));
    assert_eq!(window.agent_names().len(), 3);
    assert_eq!(window.state.ghost_deadline, None);

    // On by a reload.
    window.state.config.apply_live_config(&on, &[], &[]);
    window.state.refresh_ghosts(window.now);
    pass(&mut window, Duration::ZERO, at(70));
    pass(&mut window, HOLD, at(80));
    assert_eq!(window.agent_names().len(), 7);
}

#[test]
fn two_windows_share_the_file() {
    let files = Files::new("shared");
    let config = config(PER_HOST, SPACES);
    let mut one = files.window(&config);
    let mut two = files.window(&config);
    let start = Instant::now();
    for window in [&mut one, &mut two] {
        window.now = start;
        pass(window, Duration::ZERO, at(0));
        window.back(lab("boot-2", &LAB));
    }
    one.lose();
    pass(&mut one, Duration::ZERO, at(0));
    pass(&mut two, WRITE, at(30));
    // The other window saw it later.
    pass(&mut one, WRITE, at(30));
    assert_eq!(files.lab()["last_seen"], 1_790_000_030);
}

#[test]
fn a_remembered_agent_keeps_the_repository_of_its_worktree() {
    let files = Files::new("repository");
    let config = config(PER_HOST, SPACES);
    let mut snapshot = lab("boot-2", &LAB);
    let key = "/work/shop/.git".to_owned();
    let repositories = BTreeMap::from([("/work/resting".to_owned(), key)]);
    snapshot.agent_repositories = repositories.clone();
    files.seen(&config, snapshot, at(0));
    let mut window = files.window(&config);
    pass(&mut window, Duration::ZERO, at(60));
    let endpoints = window.state.endpoints.iter();
    let mut remembered = endpoints.filter_map(|endpoint| endpoint.remembered.as_ref());
    let remembered = remembered.next().expect("the machine is remembered");
    assert_eq!(remembered.snapshot.agent_repositories, repositories);
}
