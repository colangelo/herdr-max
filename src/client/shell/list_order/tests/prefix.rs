//! Under the prefix a number is for the row that it was drawn on (fork issue 672).

use crossterm::event::{KeyCode, KeyModifiers};

use super::*;
use crate::api::schema::Method;
use crate::config::SortMotionConfig;
use crate::input::TerminalKey;
use crate::raw_input::RawInputEvent;

const NONE: KeyModifiers = KeyModifiers::NONE;
const AGENT: KeyModifiers = KeyModifiers::ALT;

fn keyed(motion: SortMotionConfig, fold: bool) -> Config {
    let keys = "[keys]\nfocus_agent = \"prefix+alt+1..9\"\nswitch_workspace = \"prefix+1..9\"\n";
    let mut config: Config = toml::from_str(keys).expect("config");
    config.ui = super::config().ui;
    config.ui.sort_motion = motion;
    config.ui.agent_panel_fold_idle = fold;
    config
}

/// A window that draws, on these machines.
fn drawn(config: &Config, machines: &[ClientShellSnapshot]) -> ClientShellState {
    let mut state = window(config, machines);
    let mut surface = crate::client::shell::tests::surface();
    surface.boot_id = machines[0].boot_id.clone();
    state.set_pane_surface(surface);
    state.tick_sort_motion(Instant::now());
    draw(&mut state);
    state
}

fn key(state: &mut ClientShellState, code: KeyCode, modifiers: KeyModifiers) -> ClientShellInput {
    let key = TerminalKey::new(code, modifiers);
    state.handle_raw_events(vec![RawInputEvent::Key(key)])
}

fn prefix(state: &mut ClientShellState) {
    key(state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert_eq!(state.mode, ClientShellMode::Prefix);
}

/// The pane or the space that this number goes to.
fn jump(state: &mut ClientShellState, number: char, modifiers: KeyModifiers) -> String {
    let outcome = key(state, KeyCode::Char(number), modifiers);
    assert_eq!(state.mode, ClientShellMode::Terminal);
    let target = outcome.actions.iter().find_map(|action| match action {
        ClientShellAction::Endpoint { request, .. } => match &request.method {
            Method::PaneFocus(target) => Some(target.pane_id.clone()),
            Method::WorkspaceFocus(target) => Some(target.workspace_id.clone()),
            _ => None,
        },
        ClientShellAction::ActivateEndpoint { target, .. } => match target {
            Some(ClientEndpointFocusTarget::Pane(id)) => Some(id.clone()),
            Some(ClientEndpointFocusTarget::Workspace(id)) => Some(id.clone()),
            _ => None,
        },
        _ => None,
    });
    target.unwrap_or_else(|| panic!("no jump: {:?}", outcome.actions))
}

/// The next frame, as the client loop draws it after a key.
fn draw(state: &mut ClientShellState) {
    let revision = state.snapshot.as_deref().expect("snapshot").revision;
    let surface = state.pane_surface.as_mut().expect("surface");
    surface.projection_revision = revision;
    state.compose(140, 60).expect("frame");
}

const MOTIONS: [SortMotionConfig; 2] = [SortMotionConfig::Bubble, SortMotionConfig::Instant];

#[test]
fn an_agent_keeps_its_number_until_the_next_key() {
    for motion in MOTIONS {
        let sent = [("a", Working, 9), ("b", Working, 8), ("c", Working, 7)];
        let mut snapshot = machine("one", &sent, "");
        let mut state = drawn(&keyed(motion, false), &[snapshot.clone()]);
        assert_eq!(agents(&state), ["a", "b", "c"]);

        prefix(&mut state);
        set(&mut snapshot, "c", Blocked, 10);
        update(&mut state, 0, &mut snapshot);
        let start = Instant::now();
        for wait in [SETTLE, SETTLE * 2, SETTLE * 3] {
            assert!(!state.tick_sort_motion(start + wait));
            draw(&mut state);
            assert_eq!(agents(&state), ["a", "b", "c"], "{motion:?}");
        }
        assert_eq!(jump(&mut state, '1', AGENT), "a", "{motion:?}");

        // The next frame lets the list go on from there.
        draw(&mut state);
        if motion == SortMotionConfig::Bubble {
            assert_eq!(agents(&state), ["a", "b", "c"]);
            state.tick_sort_motion(start);
            assert!(state.tick_sort_motion(start + SETTLE));
            assert_eq!(agents(&state), ["a", "c", "b"]);
        } else {
            assert_eq!(agents(&state), ["c", "a", "b"]);
        }
    }
}

#[test]
fn a_space_keeps_its_number_until_the_next_key() {
    for motion in MOTIONS {
        for grouping in [SpacesGroupingConfig::Merged, SpacesGroupingConfig::PerHost] {
            let here = [("a", Working, 9), ("b", Working, 8), ("c", Idle, 7)];
            let there = [("d", Idle, 2), ("e", Idle, 1)];
            let mut machines = [machine("one", &here, ""), machine("two", &there, "")];
            let mut config = keyed(motion, false);
            config.ui.spaces_grouping = grouping;
            let mut state = drawn(&config, &machines);
            let before = spaces(&state);

            prefix(&mut state);
            set_space(&mut machines[0], "c", Blocked);
            set_space(&mut machines[1], "e", Blocked);
            for (at, machine) in machines.iter_mut().enumerate() {
                update(&mut state, at, machine);
            }
            let case = format!("{motion:?} {grouping:?}");
            assert!(!state.tick_sort_motion(Instant::now() + SETTLE * 2));
            draw(&mut state);
            assert_eq!(spaces(&state), before, "{case}");
            assert_eq!(jump(&mut state, '2', NONE), "space_b", "{case}");
            draw(&mut state);
            let held = spaces(&state) == before;
            assert_eq!(held, motion == SortMotionConfig::Bubble, "{case}");
        }
    }
}

fn set_space(snapshot: &mut ClientShellSnapshot, name: &str, status: AgentStatus) {
    set(snapshot, name, status, 20);
    let mut spaces = snapshot.workspaces.iter_mut();
    let space = spaces.find(|space| space.label == name).expect("space");
    space.agent_status = status;
}

const FOLD: [(&str, AgentStatus, u64); 4] = [
    ("a", Working, 9),
    ("b", Working, 8),
    ("i", Idle, 7),
    ("j", Idle, 6),
];

/// An idle agent shows while it has the focus.
#[test]
fn an_agent_does_not_enter_or_leave_the_fold_above_a_number() {
    let sent = [("a", Idle, 9), ("b", Working, 8), ("c", Idle, 7)];
    let mut snapshot = machine("one", &sent, "");
    snapshot.agents[0].focused = true;
    let mut config = keyed(SortMotionConfig::Bubble, true);
    config.ui.agent_panel_sort = AgentPanelSortConfig::Spaces;
    let mut state = drawn(&config, &[snapshot.clone()]);
    assert_eq!(agents(&state), ["a", "b"]);

    prefix(&mut state);
    snapshot.agents[0].focused = false;
    snapshot.agents[1].focused = true;
    set(&mut snapshot, "c", Blocked, 11);
    update(&mut state, 0, &mut snapshot);
    draw(&mut state);
    assert_eq!(agents(&state), ["a", "b", "c"]);
    assert_eq!(jump(&mut state, '2', AGENT), "b");
    draw(&mut state);
    assert_eq!(agents(&state), ["b", "c"]);
}

#[test]
fn the_rows_of_an_open_fold_stay_in_it() {
    for motion in MOTIONS {
        let mut snapshot = machine("one", &FOLD, "");
        let mut state = window(&keyed(motion, true), &[snapshot.clone()]);
        state.config.idle_agents_open = true;
        state.tick_sort_motion(Instant::now());
        assert_eq!(agents(&state), ["a", "b", "i", "j"]);

        prefix(&mut state);
        // One more idle turn for the last, work for the one before, and a new one.
        set(&mut snapshot, "j", Idle, 12);
        set(&mut snapshot, "i", Working, 11);
        let extra = machine("one", &[("new", Idle, 13)], "");
        snapshot.workspaces.extend(extra.workspaces);
        snapshot.agents.extend(extra.agents);
        update(&mut state, 0, &mut snapshot);
        let list = state.lists().agents();
        let lines = list.lines.iter().map(|line| (line.at, line.count));
        assert_eq!(lines.collect::<Vec<_>>(), [(2, 3)], "{motion:?}");
        assert_eq!(agents(&state), ["a", "b", "i", "j", "new"], "{motion:?}");
        assert_eq!(jump(&mut state, '4', AGENT), "j", "{motion:?}");
    }
}

#[test]
fn a_new_agent_is_last_and_one_that_ends_leaves_no_hole() {
    let sent = [("a", Working, 9), ("b", Working, 8), ("c", Working, 7)];
    let mut snapshot = machine("one", &sent, "");
    let mut state = drawn(&keyed(SortMotionConfig::Bubble, false), &[snapshot.clone()]);
    prefix(&mut state);
    let extra = machine("one", &[("new", Blocked, 20)], "");
    snapshot.workspaces.extend(extra.workspaces);
    snapshot.agents.extend(extra.agents);
    update(&mut state, 0, &mut snapshot);
    assert_eq!(agents(&state), ["a", "b", "c", "new"]);
    assert_eq!(spaces(&state), ["a", "b", "c", "new"]);

    snapshot.agents.retain(|agent| agent.pane_id != "a");
    update(&mut state, 0, &mut snapshot);
    assert_eq!(agents(&state), ["b", "c", "new"]);
    assert_eq!(jump(&mut state, '3', AGENT), "new");
}

/// The rows are free again with the next frame or the next wake of the timer,
/// whichever comes first.
#[test]
fn any_key_after_the_prefix_lets_the_rows_go() {
    let sent = [("a", Working, 9), ("b", Working, 8)];
    for motion in MOTIONS {
        for code in [KeyCode::Esc, KeyCode::F(9), KeyCode::Char('2')] {
            let case = format!("{motion:?} {code:?}");
            let mut snapshot = machine("one", &sent, "");
            let mut state = drawn(&keyed(motion, false), &[snapshot.clone()]);
            prefix(&mut state);
            set(&mut snapshot, "b", Blocked, 10);
            update(&mut state, 0, &mut snapshot);
            assert_eq!(agents(&state), ["a", "b"], "{case}");
            key(&mut state, code, NONE);
            // The chrome is drawn again, also for rows that go on in motion.
            assert!(state.tick_sort_motion(Instant::now()), "{case}");
            assert!(!state.holds_rows(), "{case}");
            let moved = agents(&state) == ["b", "a"];
            assert_eq!(moved, motion == SortMotionConfig::Instant, "{case}");
            assert!(!state.tick_sort_motion(Instant::now()), "{case}");
        }
    }
}

/// Two jumps can come in before a frame: the second is for the same rows.
#[test]
fn a_second_prefix_before_the_next_frame_holds_the_same_rows() {
    let sent = [("a", Working, 9), ("b", Working, 8)];
    let mut snapshot = machine("one", &sent, "");
    let config = keyed(SortMotionConfig::Instant, false);
    let mut state = drawn(&config, &[snapshot.clone()]);
    prefix(&mut state);
    set(&mut snapshot, "b", Blocked, 10);
    update(&mut state, 0, &mut snapshot);
    assert_eq!(jump(&mut state, '1', AGENT), "a");
    prefix(&mut state);
    assert_eq!(jump(&mut state, '2', AGENT), "b");
}

/// Two links to one server: its rows can show twice, or once when they move.
#[test]
fn the_prefix_itself_moves_no_row_of_a_server_with_two_links() {
    for motion in MOTIONS {
        for grouping in [SpacesGroupingConfig::Merged, SpacesGroupingConfig::PerHost] {
            let sent = [("a", Working, 9), ("b", Working, 8)];
            let one = machine("one", &sent, "");
            let mut config = keyed(motion, false);
            config.ui.spaces_grouping = grouping;
            let mut state = drawn(&config, &[one.clone(), one]);
            let before = (agents(&state), spaces(&state));
            prefix(&mut state);
            let held = (agents(&state), spaces(&state));
            assert_eq!(held, before, "{motion:?} {grouping:?}");
        }
    }
}
