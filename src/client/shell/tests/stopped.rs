//! `ui.ghosts = "all"` (fork issue 630): agents that stopped.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::background_order::machine;
use super::ghosts::{config as away, dim, lab, lit, text, Window, LAB, MERGED, PER_HOST, SPACES};
use super::*;
use crate::client::shell::ghosts::{HOLD, LIT, SEARCH};
use crate::client::shell::stopped::{KEEP, MIN_RUN};
use crate::config::{BarStyleConfig, GhostsConfig, SpacesGroupingConfig};
use crate::protocol::{ClientAgentConversation, ClientAgentIdentity};

const RUN: Duration = Duration::from_secs(MIN_RUN);
const MINUTE: Duration = Duration::from_secs(60);

fn config(grouping: SpacesGroupingConfig) -> Config {
    let mut config = away(grouping, SPACES);
    config.ui.ghosts = GhostsConfig::All;
    config
}

/// A window and the clock on the wall.
struct Clock {
    window: Window,
    wall: SystemTime,
}

impl Clock {
    fn new(config: &Config) -> Self {
        let mut clock = Self::of(Window::new(config), 0);
        clock.wait(Duration::ZERO);
        clock
    }

    fn of(window: Window, seconds: u64) -> Self {
        let wall = UNIX_EPOCH + Duration::from_secs(1_790_000_000 + seconds);
        Self { window, wall }
    }

    /// As the client loop does it.
    fn wait(&mut self, time: Duration) -> bool {
        let state = &mut self.window.state;
        self.window.now += time;
        self.wall += time;
        state.tick_remembered(self.window.now, self.wall);
        let stopped = state.tick_stopped(self.window.now, self.wall);
        state.tick_ghosts(self.window.now) | stopped
    }

    /// `Lab` sends `snapshot`.
    fn sends(&mut self, mut snapshot: ClientShellSnapshot) {
        let endpoints = self.window.state.endpoints.iter();
        let last = endpoints.filter_map(|endpoint| endpoint.snapshot.as_deref());
        snapshot.revision = last.map(|last| last.revision).max().unwrap_or(0) + 1;
        self.window.back(snapshot);
        self.wait(Duration::ZERO);
    }

    /// The rows of the agents that stopped, first row first. Opens their line.
    fn rows(&mut self) -> Vec<String> {
        self.window.state.config.stopped_agents_open = true;
        let frame = self.window.draw();
        let rows = self.window.agents().into_iter();
        rows.filter(|(_, id)| id.starts_with("stopped:"))
            .map(|(rect, _)| text(&frame, rect))
            .collect()
    }

    fn row(&mut self, name: &str) -> Rect {
        self.rows();
        let end = format!(":{name}");
        let rows = self.window.agents().into_iter();
        let mut rows = rows.filter(|(_, id)| id.starts_with("stopped:") && id.ends_with(&end));
        rows.next().unwrap_or_else(|| panic!("no row {name}")).0
    }

    fn click(&mut self, at: Rect, button: MouseButton) -> Vec<ClientShellAction> {
        let mut actions = Vec::new();
        for kind in [MouseEventKind::Down(button), MouseEventKind::Up(button)] {
            let mouse = crossterm::event::MouseEvent {
                kind,
                column: at.x + 4,
                row: at.y,
                modifiers: KeyModifiers::NONE,
            };
            let event = crate::raw_input::RawInputEvent::Mouse(mouse);
            actions.extend(self.window.state.handle_raw_events(vec![event]).actions);
        }
        actions
    }

    fn notice(&self) -> Option<String> {
        let notice = self.window.state.visible_endpoint_notice.as_ref();
        notice.map(|notice| format!("{}. {}", notice.title, notice.body))
    }
}

/// `Lab` with these agents, and with every pane it had.
fn lab_of(boot: &str, names: &[&str]) -> ClientShellSnapshot {
    let mut snapshot = lab(boot, &LAB);
    snapshot
        .agents
        .retain(|agent| names.contains(&agent.pane_id.as_str()));
    snapshot
}

fn close(snapshot: &mut ClientShellSnapshot, name: &str) {
    snapshot.panes.retain(|pane| pane.pane_id != name);
}

fn talks(snapshot: &mut ClientShellSnapshot, name: &str, reference: &str) {
    let facts = snapshot.resource_facts.get_or_insert_default();
    let identity = ClientAgentIdentity {
        conversation: Some(ClientAgentConversation {
            agent: "pi".into(),
            reference: reference.into(),
        }),
        ..Default::default()
    };
    let identities = facts.agent_identities.get_or_insert_default();
    identities.insert(name.into(), identity);
}

/// The pane the window was told to go to.
fn pane(actions: &[ClientShellAction]) -> Option<&str> {
    actions.iter().find_map(|action| match action {
        ClientShellAction::ActivateEndpoint {
            target: Some(ClientEndpointFocusTarget::Pane(id)),
            ..
        } => Some(id.as_str()),
        ClientShellAction::Endpoint { request, .. } => match &request.method {
            crate::api::schema::Method::PaneFocus(target) => Some(target.pane_id.as_str()),
            _ => None,
        },
        _ => None,
    })
}

#[test]
fn an_agent_that_ended_is_in_the_last_line() {
    for grouping in [PER_HOST, MERGED] {
        let mut config = config(grouping);
        config.ui.bar_style = BarStyleConfig::Color;
        config.ui.status_indicators = crate::config::StatusIndicatorStyle::Symbols;
        let mut clock = Clock::new(&config);
        clock.wait(RUN);
        let spaces = clock.window.space_names();
        clock.sends(lab_of("boot-2", &["asker", "waiter", "resting"]));
        // For ten seconds the row is only gone: most agents are back by then.
        let without = clock.window.draw();
        assert!(!clock.wait(HOLD - Duration::from_millis(1)));
        assert!(clock.window.draw() == without);
        assert!(clock.wait(Duration::from_millis(1)));
        let frame = clock.window.draw();
        let line = clock.window.state.hits.stopped_agents;
        assert_eq!(text(&frame, line).trim(), "▸ stopped [1]");
        let last = clock
            .window
            .agents()
            .into_iter()
            .map(|(rect, _)| rect.bottom());
        assert!(line.y >= last.max().expect("agents"));
        let header = clock.window.state.hits.agent_header;
        let header = Rect::new(header.x, header.y, 36, 1);
        let counts = text(&frame, header);
        assert_eq!(counts, text(&without, header), "counted nowhere");
        assert!(counts.contains("agents [6]"), "{counts}");
        assert_eq!(clock.window.space_names(), spaces);

        assert!(clock.click(line, MouseButton::Left).is_empty());
        let row = clock.row("builder");
        let frame = clock.window.draw();
        let builder = text(&frame, row);
        assert!(builder.ends_with(" stopped"), "{builder}");
        assert!(builder.contains("builder"), "{builder}");
        assert!(!builder.contains("working"), "{builder}");
        assert!(dim(&frame, row));
        assert_eq!(text(&frame, header), counts);
        // No number leads to it, and no key stops there.
        let numbered = clock.window.state.lists().numbered_agents();
        assert!(numbered.iter().all(|row| row.agent.pane_id != "builder"));
        assert_eq!(numbered.len(), 6);
        assert_eq!(clock.window.state.lists().reachable_agents().len(), 6);

        assert!(clock.wait(2 * MINUTE));
        assert!(clock.rows()[0].ends_with(" stopped 2m"));
        let line = clock.window.state.hits.stopped_agents;
        clock.click(line, MouseButton::Left);
        clock.window.draw();
        assert_eq!(clock.window.agents().len(), 6);

        // It has no part in the narrow layout.
        let narrow = |clock: &mut Clock| {
            clock.window.state.compose(44, 60).expect("frame");
            clock.window.state.compose(44, 60).expect("frame").frame
        };
        let shown = narrow(&mut clock);
        clock.window.state.endpoints[1].stopped = None;
        assert!(narrow(&mut clock) == shown);
    }
}

#[test]
fn only_a_named_or_pinned_agent_that_ran_for_a_while_stays() {
    let stays = |change: &dyn Fn(&mut ClientShellSnapshot), ran: Duration| {
        let mut clock = Clock::new(&config(PER_HOST));
        let mut before = lab("boot-2", &LAB);
        change(&mut before);
        clock.sends(before);
        clock.wait(ran);
        clock.sends(lab_of("boot-2", &["asker"]));
        clock.wait(HOLD);
        clock.rows().len()
    };
    assert_eq!(stays(&|_| {}, RUN), 3);
    assert_eq!(stays(&|_| {}, RUN - Duration::from_secs(1)), 0);
    let unnamed = |snapshot: &mut ClientShellSnapshot| {
        snapshot
            .agents
            .iter_mut()
            .for_each(|agent| agent.name = None);
    };
    assert_eq!(stays(&unnamed, RUN), 0);
    let titled = |snapshot: &mut ClientShellSnapshot| {
        for agent in &mut snapshot.agents {
            agent.terminal_title_stripped = agent.name.clone();
        }
    };
    assert_eq!(stays(&titled, RUN), 0, "a title is no name");
    let pinned = |snapshot: &mut ClientShellSnapshot| {
        unnamed(snapshot);
        let facts = snapshot.resource_facts.as_mut().expect("facts");
        facts.pane_pins = Some([("resting".to_owned(), 1)].into());
    };
    assert_eq!(stays(&pinned, RUN), 1);
    // The server says that it was at work before this window looked.
    let old = |snapshot: &mut ClientShellSnapshot| {
        let facts = snapshot.resource_facts.as_mut().expect("facts");
        facts.agent_changed_at = Some([("builder".to_owned(), 1_789_990_000_000)].into());
    };
    // The later changes, of the other two, have at least the time of this one.
    assert_eq!(stays(&old, MINUTE), 3);
}

#[test]
fn a_pane_that_is_closed_takes_its_agent_along() {
    let mut clock = Clock::new(&config(PER_HOST));
    clock.wait(RUN);
    let mut next = lab_of("boot-2", &["asker", "waiter"]);
    close(&mut next, "resting");
    clock.sends(next.clone());
    clock.wait(HOLD);
    assert_eq!(clock.rows().len(), 1, "`builder`, whose pane is open");
    // Also when it is closed later.
    close(&mut next, "builder");
    clock.sends(next);
    assert_eq!(clock.rows(), [""; 0]);
    assert_eq!(clock.window.state.hits.stopped_agents, Rect::default());
}

#[test]
fn a_server_that_starts_again_has_a_minute() {
    let mut clock = Clock::new(&config(PER_HOST));
    let mut before = lab("boot-2", &LAB);
    talks(&mut before, "waiter", "talk");
    clock.sends(before);
    clock.wait(RUN);
    clock.window.lose();
    clock.wait(Duration::from_secs(5));
    // The new server has the panes, and one agent already.
    let mut next = lab_of("boot-9", &["asker"]);
    close(&mut next, "waiter");
    close(&mut next, "resting");
    clock.sends(next.clone());
    clock.wait(SEARCH - Duration::from_secs(1));
    assert_eq!(clock.rows(), [""; 0]);
    next.agents.push(lab("boot-9", &LAB).agents[1].clone());
    clock.sends(next.clone());
    assert!(clock.wait(Duration::from_secs(1)));
    // `builder` was found in time. The panes of the others went with the server.
    let rows = clock.rows();
    assert_eq!(rows.len(), 2, "{rows:#?}");
    assert!(rows[0].ends_with(" stopped 1m"), "{rows:#?}");

    // Nothing starts by a click. It says what is known.
    let row = clock.row("waiter");
    assert!(clock.click(row, MouseButton::Left).is_empty());
    assert_eq!(
        clock.notice().as_deref(),
        Some(
            "waiter stopped, and its pane is gone. Its pi conversation is talk, \
             in /work/waiter. Herdr cannot resume it."
        )
    );
    clock.window.state.visible_endpoint_notice = None;
    let row = clock.row("waiter");
    clock.click(row, MouseButton::Left);
    assert!(clock.notice().is_some(), "every time");
    let row = clock.row("resting");
    assert!(clock.click(row, MouseButton::Left).is_empty());
    assert!(clock
        .notice()
        .is_some_and(|notice| notice.contains("not known")));

    // After a longer time away somebody can have closed the pane.
    let mut clock = Clock::new(&config(PER_HOST));
    clock.wait(RUN);
    clock.window.lose();
    clock.wait(SEARCH + Duration::from_secs(1));
    let mut next = lab_of("boot-9", &["asker", "builder"]);
    close(&mut next, "waiter");
    clock.sends(next);
    clock.wait(SEARCH);
    let rows = clock.rows();
    assert_eq!(rows.len(), 1, "{rows:#?}");
    assert!(rows[0].contains("resting"));
    // Since when it was not seen any more.
    assert!(rows[0].ends_with(" stopped 2m"), "{rows:#?}");
}

#[test]
fn an_agent_of_a_machine_that_is_away_is_away() {
    let mut clock = Clock::new(&config(PER_HOST));
    clock.wait(RUN);
    clock.window.lose();
    clock.wait(HOLD);
    clock.wait(5 * MINUTE);
    assert_eq!(clock.rows(), [""; 0]);
    assert!(clock
        .window
        .machine_row()
        .is_some_and(|row| row.contains("away 5m")));
    // The link is up before there is news.
    clock.window.status(ClientEndpointStatus::Online);
    clock.wait(HOLD);
    assert_eq!(clock.rows(), [""; 0]);
    clock.sends(lab_of("boot-2", &["asker", "waiter", "resting"]));
    clock.wait(HOLD);
    let rows = clock.rows();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].ends_with(" stopped 5m"), "{rows:#?}");
}

#[test]
fn a_click_goes_to_the_pane_and_the_menu_removes_the_row() {
    let mut clock = Clock::new(&config(PER_HOST));
    clock.wait(RUN);
    clock.sends(lab_of("boot-2", &["asker", "waiter"]));
    clock.wait(HOLD);
    let row = clock.row("builder");
    let actions = clock.click(row, MouseButton::Left);
    assert_eq!(pane(&actions), Some("builder"));

    let menu = |clock: &mut Clock, name: &str| {
        let row = clock.row(name);
        clock.click(row, MouseButton::Right);
        match &clock.window.state.overlay {
            Some(ClientShellOverlay::ContextMenu(menu)) => {
                let items = menu.items().into_iter();
                items.map(|item| item.label.into_owned()).collect()
            }
            _ => Vec::new(),
        }
    };
    let items = menu(&mut clock, "builder");
    assert_eq!(items, ["Go to its pane", "Remove from the list"]);
    let mut outcome = ClientShellInput::default();
    clock
        .window
        .state
        .activate_context_menu_item(0, &mut outcome);
    assert_eq!(pane(&outcome.actions), Some("builder"));
    menu(&mut clock, "builder");
    let mut outcome = ClientShellInput::default();
    clock
        .window
        .state
        .activate_context_menu_item(1, &mut outcome);
    assert!(outcome.actions.is_empty() && outcome.repaint);
    clock.wait(Duration::ZERO);
    let rows = clock.rows();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].contains("resting"));
    clock.wait(HOLD);
    assert_eq!(clock.rows().len(), 1, "it does not come back");
}

#[test]
fn a_superspace_holds_it_by_the_rules_of_an_agent_that_runs() {
    let mut config = config(MERGED);
    config.ui.superspaces = true;
    let tables = "[[superspaces]]\nname = \"build\"\nfolder = \"/work/builder\"\n";
    config.superspaces = toml::from_str::<Config>(tables)
        .expect("tables")
        .superspaces;
    let mut clock = Clock::new(&config);
    clock.wait(RUN);
    let state = &mut clock.window.state;
    state.choose_superspace(Some(0), &mut ClientShellInput::default());
    assert_eq!(clock.window.agent_names(), ["builder"]);
    clock.sends(lab_of("boot-2", &["waiter", "resting"]));
    clock.wait(HOLD);
    let rows = clock.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].contains("builder"));
    assert_eq!(clock.window.space_names(), ["builder"], "its space is open");
    let line = clock.window.state.hits.stopped_agents;
    let frame = clock.window.draw();
    assert_eq!(text(&frame, line).trim(), "▾ stopped [1]");

    // The search finds the other one too.
    let state = &mut clock.window.state;
    state.open_sidebar_search(&mut ClientShellInput::default());
    state.insert_sidebar_search_text("asker");
    clock.window.draw();
    let found = clock.window.agents();
    assert_eq!(found.len(), 1);
    assert!(found[0].1.ends_with(":asker"));

    let state = &mut clock.window.state;
    state.choose_superspace(None, &mut ClientShellInput::default());
    state.overlay = None;
    assert_eq!(clock.rows().len(), 2);
}

#[test]
fn the_search_finds_it_and_enter_goes_to_its_pane() {
    let mut clock = Clock::new(&config(PER_HOST));
    clock.wait(RUN);
    let mut next = lab_of("boot-2", &["asker", "waiter", "resting"]);
    // The space goes with its last pane, or not: the result is the agent.
    next.workspaces.remove(1);
    clock.sends(next);
    clock.wait(HOLD);
    clock.window.draw();
    let state = &mut clock.window.state;
    state.open_sidebar_search(&mut ClientShellInput::default());
    let mut keys = |bytes: &[u8]| state.handle_input_bytes(bytes).actions;
    keys(b"builder");
    clock.window.draw();
    let state = &mut clock.window.state;
    let actions = state.handle_input_bytes(b"\r").actions;
    assert_eq!(pane(&actions), Some("builder"));
    assert!(clock.window.state.overlay.is_none());
}

#[test]
fn it_joins_again_and_is_lit() {
    // The same conversation in another pane, then the same name and folder.
    for by_name in [false, true] {
        let mut clock = Clock::new(&config(PER_HOST));
        let mut before = lab("boot-2", &LAB);
        talks(&mut before, "builder", "talk");
        clock.sends(before);
        clock.wait(RUN);
        let left = lab_of("boot-2", &["asker", "waiter", "resting"]);
        clock.sends(left.clone());
        clock.wait(HOLD);
        assert_eq!(clock.rows().len(), 1);

        let resumed = |pane_id: &str| {
            let mut next = left.clone();
            let mut agent = lab("boot-2", &LAB).agents[1].clone();
            let mut pane = left.panes[0].clone();
            agent.pane_id = pane_id.into();
            agent.name = by_name.then(|| "builder".into());
            pane.pane_id = pane_id.into();
            pane.cwd = Some("/work/builder".into());
            next.panes.push(pane);
            next.agents.push(agent);
            if !by_name {
                talks(&mut next, pane_id, "talk");
            }
            next
        };
        let mut two = resumed("new");
        let other = resumed("other");
        two.agents.push(other.agents.last().expect("agent").clone());
        two.panes.push(other.panes.last().expect("pane").clone());
        if !by_name {
            talks(&mut two, "other", "talk");
        }
        clock.sends(two);
        assert_eq!(clock.rows().len(), 1, "two candidates are none");

        clock.sends(resumed("new"));
        assert_eq!(clock.rows(), [""; 0]);
        let frame = clock.window.draw();
        assert!(lit(&clock.window, &frame, clock.window.agent("new")));
        assert!(clock.wait(LIT));
        let frame = clock.window.draw();
        assert!(!lit(&clock.window, &frame, clock.window.agent("new")));
        // It counts as one run: gone again, it stays again.
        clock.sends({
            let mut next = resumed("new");
            next.agents.pop();
            next
        });
        clock.wait(HOLD);
        assert_eq!(clock.rows().len(), usize::from(by_name));
    }
}

#[test]
fn another_agent_with_the_same_name_is_another_one() {
    let mut clock = Clock::new(&config(PER_HOST));
    let twin = |snapshot: &mut ClientShellSnapshot| {
        for agent in &mut snapshot.agents {
            agent.name = Some("twin".into());
        }
        for pane in &mut snapshot.panes {
            pane.cwd = Some("/work".into());
        }
    };
    let mut before = lab("boot-2", &LAB[..3]);
    twin(&mut before);
    clock.sends(before.clone());
    clock.wait(RUN);
    before.agents.truncate(2);
    clock.sends(before);
    clock.wait(HOLD);
    assert_eq!(clock.rows().len(), 1);
}

#[test]
fn an_agent_whose_pane_starts_again_by_itself_has_not_stopped() {
    let mut clock = Clock::new(&config(PER_HOST));
    clock.wait(RUN);
    let mut next = lab_of("boot-2", &["asker", "waiter", "resting"]);
    let facts = next.resource_facts.as_mut().expect("facts");
    let suspended = crate::protocol::ClientPaneProcessState::Suspended;
    facts.pane_process = Some([("builder".to_owned(), suspended)].into());
    clock.sends(next);
    clock.wait(HOLD);
    clock.wait(MINUTE);
    assert_eq!(clock.rows(), [""; 0]);
    clock.sends(lab("boot-2", &LAB));
    clock.wait(MINUTE);
    assert_eq!(clock.rows(), [""; 0]);
}

#[test]
fn it_leaves_after_a_week_or_with_the_setting() {
    let mut clock = Clock::new(&config(PER_HOST));
    clock.wait(RUN);
    clock.sends(lab_of("boot-2", &["asker", "builder", "waiter"]));
    clock.wait(HOLD);
    clock.wait(Duration::from_secs(KEEP) - HOLD - Duration::from_secs(1));
    assert!(clock.rows()[0].ends_with(" stopped 6d"));
    assert!(clock.wait(Duration::from_secs(1)));
    assert_eq!(clock.rows(), [""; 0]);

    for ghosts in [GhostsConfig::Away, GhostsConfig::Off] {
        let mut clock = Clock::new(&config(PER_HOST));
        clock.wait(RUN);
        clock.sends(lab_of("boot-2", &["asker", "builder", "waiter"]));
        clock.wait(HOLD);
        assert_eq!(clock.rows().len(), 1);
        let mut other = config(PER_HOST);
        other.ui.ghosts = ghosts;
        clock
            .window
            .state
            .config
            .apply_live_config(&other, &[], &[]);
        assert!(clock.wait(Duration::ZERO));
        assert_eq!(clock.rows(), [""; 0]);
        let mut plain = Window::new(&other);
        plain.back(lab_of("boot-2", &["asker", "builder", "waiter"]));
        assert!(clock.window.draw() == plain.draw());
    }
}

/// A window on this machine alone.
#[test]
fn a_window_on_one_machine_has_them_too() {
    let agents = [
        ("reviewer", AgentStatus::Idle, 1),
        ("writer", AgentStatus::Working, 2),
        ("tester", AgentStatus::Idle, 3),
    ];
    let snapshot = |agents: &[(&str, AgentStatus, u64)], revision| {
        let mut snapshot = machine("boot-1", agents, "");
        let mut pane = snapshot.panes[0].clone();
        pane.pane_id = "tester".into();
        snapshot.panes.push(pane);
        snapshot.revision = revision;
        snapshot.focused_pane_id = Some("reviewer".into());
        Box::new(snapshot)
    };
    for collapsed in [false, true] {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&config(PER_HOST)));
        state.sidebar_collapsed = collapsed;
        state.set_snapshot(snapshot(&agents, 1));
        state.set_pane_surface(surface());
        let (mut now, mut wall) = (Instant::now(), SystemTime::now());
        let mut wait = |state: &mut ClientShellState, time| {
            now += time;
            wall += time;
            state.tick_remembered(now, wall);
            state.tick_stopped(now, wall)
        };
        wait(&mut state, Duration::ZERO);
        wait(&mut state, RUN);
        state.set_snapshot(snapshot(&agents[..2], 2));
        let mut picture = surface();
        picture.projection_revision = 2;
        state.set_pane_surface(picture);
        wait(&mut state, Duration::ZERO);
        assert!(wait(&mut state, HOLD));
        state.compose(110, 60).expect("frame");
        let line = state.hits.stopped_agents;
        assert_ne!(line, Rect::default());
        state.toggle_stopped_agents(&mut ClientShellInput::default());
        state.compose(110, 60).expect("frame");
        let (rect, endpoint, row) = state.hits.endpoint_agents[0].clone();
        assert_eq!(state.hits.agents.len(), 2);
        assert!(rect.y > line.y && endpoint.is_local());
        let mut outcome = ClientShellInput::default();
        state.open_stopped_agent(&endpoint, &row, &mut outcome);
        assert_eq!(pane(&outcome.actions), Some("tester"));
        // The keys go round the agents that run.
        use crate::input::{KeybindAction, KeybindMatch};
        let mut key = |action| {
            let mut outcome = ClientShellInput::default();
            state.record_binding(KeybindMatch::Action(action), &mut outcome);
            pane(&outcome.actions).map(str::to_owned)
        };
        assert_eq!(key(KeybindAction::PreviousAgent).as_deref(), Some("writer"));
        assert_eq!(key(KeybindAction::FocusAgent(2)), None);
    }
}

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_file_keeps_them_and_what_happened_without_a_window() {
    let dir = format!("herdr-stopped-{}", std::process::id());
    let dir = Folder(std::env::temp_dir().join(dir));
    let _ = std::fs::remove_dir_all(&dir.0);
    let path = dir.0.join("local-1.json");
    let machines = dir.0.join("local-1.machines.json");
    let window = |config: &Config| {
        let config = ClientShellConfig::from_config(config);
        Window::start(config.with_preferences_path(path.clone()))
    };
    // Windows get their time from the clock, because a window that closes does.
    let clock = |config: &Config| {
        let mut clock = Clock::of(window(config), 0);
        clock.wall = SystemTime::now();
        clock.wait(Duration::ZERO);
        clock
    };
    let config = config(PER_HOST);
    let mut first = clock(&config);
    first.wall -= RUN + HOLD;
    first
        .window
        .state
        .endpoints
        .iter_mut()
        .for_each(|endpoint| {
            endpoint.stopped = None;
        });
    first.wait(Duration::ZERO);
    first.sends(lab("boot-2", &LAB));
    first.wait(RUN);
    first.sends(lab_of("boot-2", &["asker", "waiter", "resting"]));
    first.wait(HOLD);
    assert_eq!(first.rows().len(), 1);
    first.window.state.close_member_file();
    drop(first);
    let text = std::fs::read_to_string(&machines).expect("file");
    assert!(text.contains("\"stopped\""), "{text}");
    assert!(text.contains("\"local\""), "{text}");

    // The next window has the row at once, also before the machine answers. An
    // agent that stopped in between is found.
    let mut second = clock(&config);
    assert_eq!(second.rows().len(), 1);
    let mut next = lab_of("boot-2", &["asker", "waiter"]);
    second.sends(next.clone());
    assert_eq!(second.rows().len(), 1);
    second.wait(HOLD);
    let rows = second.rows();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|row| row.contains("resting")));
    // This computer is one of the machines.
    let mut here = machine("boot-1", &[("reviewer", AgentStatus::Idle, 1)], "");
    let mut pane = here.panes[0].clone();
    pane.pane_id = "writer".into();
    here.panes.push(pane);
    here.revision = 50;
    second.window.state.set_snapshot(Box::new(here));
    let mut picture = surface();
    picture.projection_revision = 50;
    second.window.state.set_pane_surface(picture);
    second.wait(Duration::ZERO);
    second.wait(HOLD);
    assert_eq!(second.rows().len(), 3);
    // One whose pane is closed goes from the file as well.
    close(&mut next, "builder");
    second.sends(next);
    second.window.state.close_member_file();
    let text = std::fs::read_to_string(&machines).expect("file");
    let file: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(
        file["machines"]["local"]["stopped"][0]["agent"]["name"],
        "writer"
    );
    // `writer` runs again in the next one.
    let mut third = clock(&config);
    let rows = third.rows();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].contains("resting"));
    drop(third);

    let mut away = super::ghosts::config(PER_HOST, SPACES);
    away.ui.ghosts = GhostsConfig::Away;
    let mut other = clock(&away);
    other.sends(lab("boot-2", &LAB));
    assert_eq!(other.rows(), [""; 0]);
    other.window.state.close_member_file();
    let text = std::fs::read_to_string(&machines).expect("file");
    assert!(!text.contains("\"stopped\"") && !text.contains("\"local\""));
}
