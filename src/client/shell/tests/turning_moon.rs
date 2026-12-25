//! What moves in a space row while an agent of the space is in a turn of its
//! own: the icon, and the light on the name (fork issue 540).

use super::background_order::{machine, two_machines};
use super::space_appearance::compose;
use super::*;

const BLOCK: [&str; 5] = ["⣾", "⣽", "⣻", "⢿", "⡿"];

fn state_with(snapshot: ClientShellSnapshot, config: &Config) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
    state.set_snapshot(Box::new(snapshot));
    state.set_pane_surface(surface());
    state
}

fn three_spaces() -> ClientShellSnapshot {
    machine(
        "boot-1",
        &[
            ("turn", AgentStatus::Working, 1),
            ("held", AgentStatus::Working, 2),
            ("done", AgentStatus::Done, 3),
        ],
        "held",
    )
}

/// The state icon of each named space over five ticks.
fn icons<const N: usize>(state: &mut ClientShellState, names: [&str; N]) -> [Vec<String>; N] {
    // The icon right before the name, in every list.
    let rows: Config =
        toml::from_str("[ui.sidebar.spaces]\nrows = [[\"state_icon\", \"workspace\"]]\n")
            .expect("config");
    state.config.spaces = rows.ui.sidebar.spaces;
    let mut seen = names.map(|_| Vec::new());
    for tick in 0..5 {
        state.config.spinner_frame = tick;
        let frame = compose(state);
        for (name, seen) in names.iter().zip(&mut seen) {
            let (x, y) = frame.find(name);
            seen.push(frame.cell(x - 2, y).symbol.clone());
        }
    }
    seen
}

#[test]
fn a_space_with_a_foreground_turn_turns_its_icon() {
    let mut state = state_with(three_spaces(), &Config::default());
    let still =
        |state: &ClientShellState, status| vec![state.config.state_icon(status).to_owned(); 5];
    let [turn, held, done] = icons(&mut state, ["turn", "held", "done"]);
    assert_eq!(turn, BLOCK);
    assert_eq!(held, still(&state, AgentStatus::Working), "background only");
    assert!(done.iter().all(|icon| *icon == done[0]), "{done:?}");

    let mut config = Config::default();
    config.ui.status_spinner = crate::config::StatusSpinnerConfig::Off;
    let mut state = state_with(three_spaces(), &config);
    let [turn] = icons(&mut state, ["turn"]);
    assert_eq!(turn, still(&state, AgentStatus::Working), "spinner off");
}

#[test]
fn the_icon_turns_in_the_merged_list_and_stops_with_its_machine() {
    let mut state = two_machines("blocked, working, background, done, idle");
    state.set_pane_surface(surface());
    let [turn, held] = icons(&mut state, ["turn", "held"]);
    assert_eq!(turn, BLOCK);
    assert!(held.iter().all(|icon| *icon == held[0]), "{held:?}");

    // The other machine's agent starts a turn, then the machine drops out.
    let remote = state.endpoints[1].endpoint_id.clone();
    let working = machine("remote-boot", &[("held", AgentStatus::Working, 2)], "");
    state.set_endpoint_snapshot(&remote, Box::new(working));
    let [held] = icons(&mut state, ["held"]);
    assert_eq!(held[1], BLOCK[1]);
    state.set_endpoint_status(
        &remote,
        crate::client::endpoint::ClientEndpointStatus::Reconnecting,
    );
    let [held] = icons(&mut state, ["held"]);
    assert!(held.iter().all(|icon| *icon == held[0]), "{held:?}");
}

#[test]
fn a_collapsed_group_turns_for_a_worktree_inside_it() {
    let mut snapshot = three_spaces();
    for (index, linked) in [(2, false), (0, true)] {
        snapshot.workspaces[index].worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: linked,
        });
    }
    let collapsed = HashSet::from(["repo".to_owned()]);
    let turns = |collapsed: &HashSet<String>| {
        let parent = &snapshot.workspaces[2];
        let status =
            super::super::sidebar::displayed_workspace_status(&snapshot, parent, collapsed);
        super::super::sidebar::space_icon_turns(&snapshot, parent, status, collapsed)
    };
    assert!(turns(&collapsed));
    assert!(
        !turns(&HashSet::new()),
        "open, the worktree has its own row"
    );
}

#[test]
fn a_turning_space_keeps_the_tick_armed_without_agent_rows() {
    let mut state = state_with(three_spaces(), &Config::default());
    let now = std::time::Instant::now();
    let due = now + state.config.status_spinner_interval;
    compose(&mut state);
    state.hits.agents.clear();
    assert!(!state.tick_activity(now));
    assert!(state.tick_activity(due));

    // With only background work left, nothing turns and the tick stops.
    let mut snapshot = three_spaces();
    snapshot.workspaces[0].agent_status = AgentStatus::Idle;
    snapshot.agents[0].agent_status = AgentStatus::Idle;
    let mut state = state_with(snapshot, &Config::default());
    compose(&mut state);
    state.hits.agents.clear();
    assert!(!state.tick_activity(now));
    assert!(!state.tick_activity(due));
    assert!(state.activity_deadline.is_none());
}

#[test]
fn a_light_runs_over_the_name_of_a_busy_space() {
    let mut state = state_with(three_spaces(), &Config::default());
    let colours = |state: &mut ClientShellState, name: &str, frame: u8| {
        state.config.spinner_frame = frame;
        let drawn = compose(state);
        let (x, y) = drawn.find(name);
        (0..name.len() as u16)
            .map(|cell| drawn.cell(x + cell, y).fg)
            .collect::<Vec<_>>()
    };
    // The name has no colour of its own, so the light has the working colour.
    let light = crate::protocol::color_to_u32(state.config.state_color(AgentStatus::Working));
    for frame in 0..4 {
        let turn = colours(&mut state, "turn", frame);
        assert_eq!(
            turn.iter().position(|colour| *colour == light),
            Some(usize::from(frame))
        );
    }
    let rest = colours(&mut state, "turn", 7);
    assert!(rest.iter().all(|colour| *colour == rest[0]), "{rest:?}");
    for frame in 0..4 {
        for name in ["held", "done"] {
            let still = colours(&mut state, name, frame);
            assert!(still.iter().all(|colour| *colour == still[0]), "{name}");
        }
    }
    state.config.status_spinner = crate::config::StatusSpinnerConfig::Off;
    let off = colours(&mut state, "turn", 1);
    assert!(off.iter().all(|colour| *colour == off[0]), "spinner off");
}
