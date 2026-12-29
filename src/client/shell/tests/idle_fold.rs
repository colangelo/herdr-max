//! `ui.agent_panel_fold_idle` (fork issue 631): the idle agents in one line.

use super::background_order::machine;
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::config::{AgentPanelSortConfig, BarStyleConfig, SortMotionConfig};
use crate::input::{KeybindAction, KeybindMatch};

const COLS: u16 = 120;
const ROWS: u16 = 70;
/// `prefix+y`, bound to `toggle_idle_agents` by [`config`].
const TOGGLE: &[u8] = b"\x02y";

/// Two idle agents to fold, and one of each kind that stays out: `pinned` is
/// idle but pinned, `served` is idle with a shell still running.
const AGENTS: [(&str, AgentStatus, u64); 8] = [
    ("reviewer", AgentStatus::Idle, 1),
    ("writer", AgentStatus::Working, 2),
    ("tester", AgentStatus::Idle, 3),
    ("asker", AgentStatus::Blocked, 4),
    ("served", AgentStatus::Idle, 5),
    ("pinned", AgentStatus::Idle, 6),
    ("finished", AgentStatus::Working, 7),
    ("unknown", AgentStatus::Unknown, 8),
];

fn config(sort: AgentPanelSortConfig) -> Config {
    let mut config: Config =
        toml::from_str("[keys]\ntoggle_idle_agents = \"prefix+y\"\n").expect("config");
    config.ui.agent_panel_fold_idle = true;
    config.ui.agent_panel_sort = sort;
    config.ui.sort_motion = SortMotionConfig::Instant;
    config.ui.show_agent_numbers = true;
    config.ui.sidebar_width = 40;
    config.ui.sidebar_max_width = 60;
    config
}

fn focus(snapshot: &mut ClientShellSnapshot, name: &str) {
    for agent in &mut snapshot.agents {
        agent.focused = agent.pane_id == name;
    }
    snapshot.focused_pane_id = Some(name.into());
}

fn set_status(snapshot: &mut ClientShellSnapshot, name: &str, status: AgentStatus) {
    let agent = snapshot
        .agents
        .iter_mut()
        .find(|agent| agent.pane_id == name)
        .expect("agent");
    agent.agent_status = status;
    agent.state_change_seq += 100;
}

fn local() -> ClientShellSnapshot {
    let mut snapshot = machine("boot-1", &AGENTS, "");
    let facts = snapshot.resource_facts.as_mut().expect("facts");
    facts.pane_pins = Some([("pinned".to_owned(), 1)].into_iter().collect());
    facts.background_count = Some([("served".to_owned(), 1)].into_iter().collect());
    focus(&mut snapshot, "writer");
    snapshot
}

/// The state with `finished` done and not looked at, and its snapshot.
fn state_of(config: &Config) -> (ClientShellState, ClientShellSnapshot) {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
    let mut snapshot = local();
    state.set_snapshot(Box::new(snapshot.clone()));
    state.set_pane_surface(surface());
    set_status(&mut snapshot, "finished", AgentStatus::Done);
    state.set_snapshot(Box::new(snapshot.clone()));
    (state, snapshot)
}

fn one(sort: AgentPanelSortConfig) -> ClientShellState {
    state_of(&config(sort)).0
}

/// Adds the machine `Studio` with an idle, a focused idle and a working agent.
fn add_studio(state: &mut ClientShellState) -> ClientEndpointId {
    let profile = SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").expect("id"),
        label: "Studio".into(),
        target: "dev@studio.example".into(),
        session: "agents".into(),
        enabled: true,
    };
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let mut snapshot = machine(
        "remote-boot",
        &[
            ("far-idle", AgentStatus::Idle, 1),
            ("far-focused", AgentStatus::Idle, 2),
            ("far-writer", AgentStatus::Working, 3),
        ],
        "",
    );
    focus(&mut snapshot, "far-focused");
    state.set_endpoint_snapshot(&remote, Box::new(snapshot));
    remote
}

/// One machine, or that one and `Studio`.
fn state_with(sort: AgentPanelSortConfig, machines: usize) -> ClientShellState {
    let mut state = one(sort);
    if machines == 2 {
        add_studio(&mut state);
    }
    state
}

fn draw(state: &mut ClientShellState) -> FrameData {
    state.compose(COLS, ROWS).expect("frame").frame
}

/// The rects of the drawn agents, first row first.
fn agent_rects(state: &ClientShellState) -> Vec<(Rect, String)> {
    let hits = &state.hits;
    let mut rows = hits
        .endpoint_agents
        .iter()
        .map(|(rect, _, id)| (*rect, id.clone()))
        .chain(hits.agents.iter().cloned())
        .collect::<Vec<_>>();
    rows.sort_by_key(|(rect, _)| rect.y);
    rows
}

/// The names in the panel and the text of the idle line, first row first.
fn panel(state: &mut ClientShellState) -> Vec<String> {
    let text = frame_rows(&draw(state));
    let mut rows = agent_rects(state);
    let line = state.hits.idle_agents;
    if !line.is_empty() {
        let text = text[usize::from(line.y)]
            .chars()
            .take(usize::from(line.width))
            .collect::<String>();
        rows.push((line, text.trim().to_owned()));
        rows.sort_by_key(|(rect, _)| rect.y);
    }
    rows.into_iter().map(|(_, name)| name).collect()
}

fn header(state: &mut ClientShellState) -> String {
    let text = frame_rows(&draw(state));
    text[usize::from(state.hits.agent_header.y)].clone()
}

fn click_line(state: &mut ClientShellState) -> ClientShellInput {
    let rect = state.hits.idle_agents;
    assert!(!rect.is_empty(), "no idle line");
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + 1,
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })])
}

/// The agent a key goes to, on this machine or another one.
fn target(state: &mut ClientShellState, action: KeybindAction) -> Option<String> {
    let mut outcome = ClientShellInput::default();
    state.record_binding(KeybindMatch::Action(action), &mut outcome);
    outcome.actions.iter().find_map(|action| match action {
        ClientShellAction::Endpoint { request, .. } => match &request.method {
            crate::api::schema::Method::PaneFocus(target) => Some(target.pane_id.clone()),
            _ => None,
        },
        ClientShellAction::ActivateEndpoint {
            target: Some(ClientEndpointFocusTarget::Pane(pane_id)),
            ..
        } => Some(pane_id.clone()),
        _ => None,
    })
}

const SPACES: AgentPanelSortConfig = AgentPanelSortConfig::Spaces;
const PRIORITY: AgentPanelSortConfig = AgentPanelSortConfig::Priority;

#[test]
fn the_fold_is_off_by_default() {
    let mut config = config(SPACES);
    assert!(!Config::default().ui.agent_panel_fold_idle);
    config.ui.agent_panel_fold_idle = false;
    let (mut state, _) = state_of(&config);
    let before = panel(&mut state);
    assert_eq!(before.len(), AGENTS.len());
    assert!(state.hits.idle_agents.is_empty());
    state.handle_input_bytes(TOGGLE);
    assert_eq!(panel(&mut state), before);
    assert!(!state.config.idle_agents_open);
}

#[test]
fn idle_agents_are_one_last_line_that_a_click_opens_and_closes() {
    for (sort, shown, idle) in [
        (
            SPACES,
            ["pinned", "writer", "asker", "served", "finished", "unknown"],
            ["reviewer", "tester"],
        ),
        (
            PRIORITY,
            ["pinned", "asker", "finished", "writer", "served", "unknown"],
            ["tester", "reviewer"],
        ),
    ] {
        let mut state = one(sort);
        let closed = [shown.as_slice(), &["▸ idle [2]"]].concat();
        assert_eq!(panel(&mut state), closed, "{sort:?}");
        assert!(header(&mut state).contains("agents [8]"));

        let outcome = click_line(&mut state);
        assert!(outcome.repaint && outcome.actions.is_empty());
        let open = [shown.as_slice(), &["▾ idle [2]"], &idle].concat();
        assert_eq!(panel(&mut state), open, "{sort:?}");
        assert!(header(&mut state).contains("agents [8]"));

        click_line(&mut state);
        assert_eq!(panel(&mut state), closed, "{sort:?}");
        state.handle_input_bytes(TOGGLE);
        assert_eq!(panel(&mut state), open, "{sort:?}");
    }
}

#[test]
fn the_line_is_bright_and_the_coloured_header_counts_what_it_hides() {
    let mut config = config(SPACES);
    config.ui.bar_style = BarStyleConfig::Color;
    let (mut state, _) = state_of(&config);
    let frame = draw(&mut state);
    let line = state.hits.idle_agents;
    let cell =
        &frame.cells[usize::from(line.y) * usize::from(frame.width) + usize::from(line.x + 1)];
    assert_eq!(cell.symbol, "▸");
    assert_eq!(
        cell.fg,
        crate::protocol::color_to_u32(state.config.palette.text)
    );
    let header = header(&mut state);
    assert!(header.contains("agents [8]"), "{header}");
    // `tester`, `reviewer` and `pinned`; `served` counts as background work.
    let idle = state.config.state_icon(AgentStatus::Idle);
    assert!(header.contains(&format!("{idle} 3")), "{header}");
}

/// The number of the edge row and the rows in view add up to the title, also when the
/// closed line is out of view (fork issue 700).
#[test]
fn a_closed_line_out_of_view_counts_as_the_agents_behind_it() {
    let mut config = config(SPACES);
    config.ui.bar_style = BarStyleConfig::Color;
    let (mut state, _) = state_of(&config);
    let frame = state.compose(COLS, 24).expect("frame").frame;
    assert!(state.hits.idle_agents.is_empty(), "the line is out of view");
    let edges = state.hits.overflow_edges.iter();
    let edge = edges.filter(|(_, agents, above, _)| *agents && !above);
    let edge = edge.map(|(rect, ..)| *rect).next().expect("edge row");
    let edge = &frame_rows(&frame)[usize::from(edge.y)];
    let hidden = AGENTS.len() - agent_rects(&state).len();
    assert!(edge.contains(&format!("↓ more [{hidden}]")), "{edge}");
    let idle = state.config.state_icon(AgentStatus::Idle);
    assert!(edge.contains(&format!("{idle} 2")), "{edge}");
}

#[test]
fn several_machines_fold_into_one_line_and_an_offline_one_stays_out() {
    let mut state = one(SPACES);
    let remote = add_studio(&mut state);
    // The focused pane of a machine the user is not on is not the focused agent.
    assert_eq!(
        panel(&mut state),
        [
            "pinned",
            "writer",
            "asker",
            "served",
            "finished",
            "unknown",
            "far-writer",
            "▸ idle [4]"
        ]
    );
    assert!(header(&mut state).contains("agents [11]"));

    state.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
    assert_eq!(
        panel(&mut state),
        [
            "pinned",
            "writer",
            "asker",
            "served",
            "finished",
            "unknown",
            "far-idle",
            "far-focused",
            "far-writer",
            "▸ idle [2]"
        ]
    );
    assert!(header(&mut state).contains("agents [11]"));
}

#[test]
fn numbers_and_keys_follow_the_drawn_rows() {
    for sort in [SPACES, PRIORITY] {
        for machines in [1, 2] {
            for open in [false, true] {
                let case = format!("{sort:?}, {machines} machines, open: {open}");
                let mut state = state_with(sort, machines);
                state.config.idle_agents_open = open;
                let frame = draw(&mut state);
                let rows = agent_rects(&state);
                let agents = AGENTS.len() + if machines == 1 { 0 } else { 3 };
                let hidden = if machines == 1 { 2 } else { 4 };
                assert_eq!(rows.len(), agents - if open { 0 } else { hidden }, "{case}");
                for (index, (rect, name)) in rows.iter().enumerate() {
                    let cell = usize::from(rect.y + 1) * usize::from(frame.width)
                        + usize::from(rect.x + 1);
                    let symbol = crate::config::jump_symbol(index).expect("symbol");
                    assert_eq!(frame.cells[cell].symbol, symbol.to_string(), "{case}");
                    assert_eq!(
                        target(&mut state, KeybindAction::FocusAgent(index)).as_ref(),
                        Some(name),
                        "{case}"
                    );
                }
                let past = KeybindAction::FocusAgent(rows.len());
                assert!(!state.indexed_navigation_target_exists(&KeybindMatch::Action(past)));
                assert_eq!(target(&mut state, past), None, "{case}");
            }
        }
    }
}

/// An open fold with a machine that is not online above it: the numbers skip what
/// a key cannot reach.
#[test]
fn an_offline_machine_does_not_shift_the_numbers_of_the_open_fold() {
    let mut state = one(SPACES);
    let remote = add_studio(&mut state);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
    state.config.idle_agents_open = true;
    let frame = draw(&mut state);
    let reviewer = agent_rects(&state)
        .into_iter()
        .find(|(_, name)| name == "reviewer")
        .expect("reviewer")
        .0;
    let cell = usize::from(reviewer.y + 1) * usize::from(frame.width) + usize::from(reviewer.x + 1);
    assert_eq!(frame.cells[cell].symbol, "7");
    assert_eq!(
        target(&mut state, KeybindAction::FocusAgent(6)).as_deref(),
        Some("reviewer")
    );
}

/// Steps through the panel with `action` until it is back at the start. The server
/// answers each step with the new focus.
fn walk(
    state: &mut ClientShellState,
    snapshot: &mut ClientShellSnapshot,
    action: KeybindAction,
) -> Vec<String> {
    let start = snapshot.focused_pane_id.clone().expect("focus");
    let mut seen = Vec::new();
    for _ in 0..=AGENTS.len() {
        draw(state);
        let next = target(state, action).expect("target");
        focus(snapshot, &next);
        state.set_snapshot(Box::new(snapshot.clone()));
        seen.push(next.clone());
        if next == start {
            break;
        }
    }
    seen
}

#[test]
fn next_and_previous_agent_walk_the_drawn_rows() {
    for sort in [SPACES, PRIORITY] {
        let (mut state, mut snapshot) = state_of(&config(sort));
        for open in [false, true] {
            state.config.idle_agents_open = open;
            let drawn = panel(&mut state)
                .into_iter()
                .filter(|name| !name.contains("idle"))
                .collect::<Vec<_>>();
            let at = drawn
                .iter()
                .position(|name| name == "writer")
                .expect("writer");
            let mut forward = drawn.clone();
            forward.rotate_left(at + 1);
            assert_eq!(
                walk(&mut state, &mut snapshot, KeybindAction::NextAgent),
                forward,
                "{sort:?}, open: {open}"
            );
            let mut back = drawn;
            back.rotate_left(at);
            back.reverse();
            assert_eq!(
                walk(&mut state, &mut snapshot, KeybindAction::PreviousAgent),
                back,
                "{sort:?}, open: {open}"
            );
        }
    }
}

#[test]
fn an_agent_leaves_the_fold_when_it_is_focused_or_changes_state() {
    let (mut state, mut snapshot) = state_of(&config(SPACES));
    focus(&mut snapshot, "tester");
    state.set_snapshot(Box::new(snapshot.clone()));
    let rows = panel(&mut state);
    assert!(rows.contains(&"tester".to_owned()), "{rows:?}");
    assert_eq!(rows.last().map(String::as_str), Some("▸ idle [1]"));

    // Without its focus it is back in the fold.
    focus(&mut snapshot, "writer");
    state.set_snapshot(Box::new(snapshot.clone()));
    let rows = panel(&mut state);
    assert!(!rows.contains(&"tester".to_owned()), "{rows:?}");
    assert_eq!(rows.last().map(String::as_str), Some("▸ idle [2]"));

    set_status(&mut snapshot, "tester", AgentStatus::Working);
    set_status(&mut snapshot, "reviewer", AgentStatus::Blocked);
    state.set_snapshot(Box::new(snapshot));
    let rows = panel(&mut state);
    assert_eq!(rows.len(), AGENTS.len(), "{rows:?}");
    assert!(state.hits.idle_agents.is_empty());
}

/// A row in motion passes one drawn row per step: what the fold hides is not in
/// its way.
#[test]
fn an_agent_that_leaves_the_fold_does_not_step_through_hidden_rows() {
    let mut config = config(PRIORITY);
    config.ui.sort_motion = SortMotionConfig::Bubble;
    for machines in [1, 2] {
        let (mut state, mut snapshot) = state_of(&config);
        if machines == 2 {
            add_studio(&mut state);
        }
        draw(&mut state);
        let now = std::time::Instant::now();
        state.tick_sort_motion(now);
        set_status(&mut snapshot, "reviewer", AgentStatus::Blocked);
        state.set_snapshot(Box::new(snapshot));
        // New to the drawn rows, so it is at its place at once: under the pin.
        assert_eq!(panel(&mut state)[1], "reviewer", "{machines} machines");
        state.tick_sort_motion(now);
        assert_eq!(panel(&mut state)[1], "reviewer", "{machines} machines");
    }
}

#[test]
fn a_search_looks_inside_the_fold() {
    for machines in [1, 2] {
        let mut state = state_with(SPACES, machines);
        draw(&mut state);
        state.handle_input_bytes(b"\x02\x0b");
        // An empty field filters nothing, so the line stays.
        assert_eq!(
            panel(&mut state).last().map(String::as_str),
            Some(if machines == 1 {
                "▸ idle [2]"
            } else {
                "▸ idle [4]"
            })
        );
        state.handle_input_bytes(b"tester");
        assert_eq!(panel(&mut state), ["tester"]);
        // The number of a result is the one its key goes by.
        let frame = draw(&mut state);
        let rect = agent_rects(&state)[0].0;
        let cell = usize::from(rect.y + 1) * usize::from(frame.width) + usize::from(rect.x + 1);
        let index = (0..11)
            .find(|index| {
                target(&mut state, KeybindAction::FocusAgent(*index)).as_deref() == Some("tester")
            })
            .expect("number");
        assert_eq!(
            frame.cells[cell].symbol,
            crate::config::jump_symbol(index)
                .expect("symbol")
                .to_string()
        );
    }
}

#[test]
fn the_collapsed_sidebar_has_a_narrow_line() {
    for machines in [1, 2] {
        let mut state = state_with(SPACES, machines);
        state.sidebar_collapsed = true;
        let (rows, closed, open) = if machines == 1 {
            (6, "▸2", "▾2")
        } else {
            (7, "▸4", "▾4")
        };
        let names = panel(&mut state);
        assert_eq!(names.len(), rows + 1, "{names:?}");
        assert_eq!(names.last().map(String::as_str), Some(closed));
        click_line(&mut state);
        let names = panel(&mut state);
        assert_eq!(names[rows], open, "{names:?}");
        assert_eq!(names.len(), AGENTS.len() + 1 + (machines - 1) * 3);
    }
}

#[test]
fn the_mobile_switcher_folds_nothing() {
    let mut state = one(SPACES);
    state.compose(44, 200).expect("mobile frame");
    assert!(state.mobile_layout_active());
    assert_eq!(state.lists().fold, super::super::agent_fold::Fold::Off);
    let mut names = Vec::new();
    for index in 0..AGENTS.len() {
        names.extend(target(&mut state, KeybindAction::FocusAgent(index)));
    }
    assert_eq!(names.len(), AGENTS.len());
}

#[test]
fn the_line_scrolls_with_the_rows() {
    let mut config = config(SPACES);
    config.ui.sidebar_overflow = crate::config::SidebarOverflowConfig::Off;
    let (mut state, mut snapshot) = state_of(&config);
    state.config.idle_agents_open = true;
    let rows = 24;
    state.compose(COLS, rows).expect("frame");
    assert!(state.hits.agent_max_scroll > 0);
    // Focus goes to the last row under the line, which comes into view whole.
    focus(&mut snapshot, "tester");
    state.set_snapshot(Box::new(snapshot));
    state.config.follow_agent = true;
    state.compose(COLS, rows).expect("frame");
    assert_eq!(
        agent_rects(&state).last().map(|(_, name)| name.as_str()),
        Some("tester")
    );
    // Eight agents and the line are nine entries to scroll through.
    let metrics = state.hits.agent_scroll_metrics.expect("metrics");
    assert_eq!(metrics.offset_from_bottom, 0);
    assert_eq!(
        state.agent_scroll
            + agent_rects(&state).len()
            + usize::from(!state.hits.idle_agents.is_empty()),
        AGENTS.len() + 1
    );
}

/// The same across machines, where a key scrolls to the row it goes to.
#[test]
fn a_key_scrolls_to_a_row_under_the_line() {
    let mut config = config(SPACES);
    config.ui.sidebar_overflow = crate::config::SidebarOverflowConfig::Off;
    let (mut state, _) = state_of(&config);
    add_studio(&mut state);
    state.config.idle_agents_open = true;
    state.config.follow_agent = false;
    state.compose(COLS, 24).expect("frame");
    let shows = |state: &ClientShellState, name: &str| {
        agent_rects(state).iter().any(|(_, drawn)| drawn == name)
    };
    // Seven rows, the line, then `reviewer` and `tester`.
    assert!(!shows(&state, "tester"));
    assert_eq!(
        target(&mut state, KeybindAction::FocusAgent(8)).as_deref(),
        Some("tester")
    );
    state.compose(COLS, 24).expect("frame");
    assert!(shows(&state, "tester"));
}

#[test]
fn the_open_line_survives_a_restart_of_the_client() {
    let path =
        std::env::temp_dir().join(format!("herdr-shell-idle-fold-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let config = config(SPACES);
    let start = || {
        ClientShellState::new(
            ClientShellConfig::from_config(&config).with_preferences_path(path.clone()),
        )
    };
    let mut state = start();
    assert!(!state.config.idle_agents_open);
    state.toggle_idle_agents(&mut ClientShellInput::default());
    assert!(start().config.idle_agents_open);

    // A reload of the config leaves it as the user put it.
    state.config.apply_live_config(&config, &[], &[]);
    assert!(state.config.idle_agents_open);
    state.toggle_idle_agents(&mut ClientShellInput::default());
    assert!(!start().config.idle_agents_open);
    std::fs::remove_file(path).expect("remove preferences");
}

#[test]
fn the_setting_applies_on_reload() {
    let mut on = config(SPACES);
    let (mut state, _) = state_of(&on);
    on.ui.agent_panel_fold_idle = false;
    state.config.apply_live_config(&on, &[], &[]);
    assert_eq!(panel(&mut state).len(), AGENTS.len());
}

#[test]
fn the_key_is_in_the_help_panel_and_has_no_default() {
    for (config, expected) in [(Config::default(), "unset"), (config(SPACES), "prefix+y")] {
        let groups = crate::input::keybind_help_groups(&config.keybinds(), &config.prefix_keys());
        let row = groups
            .iter()
            .flat_map(|(_, rows)| rows)
            .find(|(_, row)| row.as_ref() == "show or fold idle agents");
        assert_eq!(row.map(|(binding, _)| binding.as_str()), Some(expected));
    }
}
