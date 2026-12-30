//! `ui.superspaces` (fork issue 630): named filters over both lists.

use super::background_order::machine;
use super::ghosts::{
    config as sidebar, dim, lab, secs, text, Window, COLS, LAB, MERGED, PER_HOST, PRIORITY, ROWS,
    SPACES,
};
use super::*;
use crate::client::shell::ghosts::HOLD;
use crate::client::shell::superspaces::tests::MADE;
use crate::config::{BarStyleConfig, SpacesGroupingConfig, WorkspaceSortConfig};
use crate::input::{KeybindAction, KeybindMatch};

const WIDTH: u16 = 36;
/// `site` has agents on two machines, `lab` one machine.
const TABLES: &str = r#"
[[superspaces]]
name = "site"
folder = ["~/dev/site"]

[[superspaces]]
name = "lab"
machine = ["lab"]
"#;

pub(super) fn with(mut config: Config, tables: &str) -> Config {
    config.ui.superspaces = true;
    // The tables alone, so that a test says what it is about.
    config.ui.superspace_machines = tables.is_empty();
    config.superspaces = toml::from_str::<Config>(tables)
        .expect("tables")
        .superspaces;
    config
}

pub(super) fn config(grouping: SpacesGroupingConfig) -> Config {
    with(sidebar(grouping, SPACES), TABLES)
}

fn placed(mut snapshot: ClientShellSnapshot, folders: &[(&str, &str)]) -> ClientShellSnapshot {
    let pane = snapshot.panes[0].clone();
    snapshot.panes = folders
        .iter()
        .map(|(name, folder)| {
            let mut pane = pane.clone();
            pane.pane_id = (*name).into();
            pane.cwd = Some((*folder).into());
            pane
        })
        .collect();
    snapshot
}

/// The agents of this machine. The open pane is that of `reviewer`.
fn here() -> ClientShellSnapshot {
    let agents = [
        ("reviewer", AgentStatus::Idle, 1),
        ("writer", AgentStatus::Working, 2),
    ];
    let folders = [
        ("reviewer", "/Users/dev/notes"),
        ("writer", "/Users/dev/dev/site"),
    ];
    let mut snapshot = placed(machine("boot-1", &agents, ""), &folders);
    snapshot.focused_pane_id = Some("reviewer".into());
    snapshot.agents[0].focused = true;
    snapshot
}

pub(super) fn there() -> ClientShellSnapshot {
    let folders = [
        ("asker", "/home/dev/other"),
        ("builder", "/home/dev/dev/site/pages"),
        ("waiter", "/home/dev/other"),
        ("resting", "/home/dev/other"),
    ];
    placed(lab("boot-2", &LAB), &folders)
}

pub(super) fn start(config: ClientShellConfig) -> Window {
    let mut window = Window::start(config);
    window.state.set_snapshot(Box::new(here()));
    window.back(there());
    window
}

pub(super) fn window(config: &Config) -> Window {
    start(ClientShellConfig::from_config(config))
}

pub(super) fn choose(window: &mut Window, name: &str) -> ClientShellInput {
    let list = window.state.config.superspaces.list();
    let place = list.iter().position(|superspace| superspace.name == name);
    assert!(place.is_some() || name == "all", "{name}");
    let mut outcome = ClientShellInput::default();
    window.state.choose_superspace(place, &mut outcome);
    outcome
}

/// The rows of the header, without the blank one that ends it.
pub(super) fn header(window: &mut Window) -> Vec<String> {
    let frame = window.draw();
    let area = window.state.hits.superspaces.area;
    text(&frame, area)
        .trim_end()
        .lines()
        .map(str::to_owned)
        .collect()
}

pub(super) fn click(window: &mut Window, at: Rect) -> ClientShellInput {
    let mouse = |kind| {
        crate::raw_input::RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind,
            column: at.x + 1,
            row: at.y,
            modifiers: KeyModifiers::NONE,
        })
    };
    let events = vec![
        mouse(MouseEventKind::Down(MouseButton::Left)),
        mouse(MouseEventKind::Up(MouseButton::Left)),
    ];
    window.state.handle_raw_events(events)
}

pub(super) fn key(window: &mut Window, action: KeybindAction) -> Option<ClientShellAction> {
    let mut outcome = ClientShellInput::default();
    let action = KeybindMatch::Action(action);
    window.state.record_binding(action, &mut outcome);
    outcome.actions.into_iter().next()
}

/// The pane or the space that a key goes to.
pub(super) fn goal(action: Option<ClientShellAction>) -> Option<String> {
    use crate::api::schema::Method;
    match action? {
        ClientShellAction::ActivateEndpoint { target, .. } => match target? {
            ClientEndpointFocusTarget::Pane(id) | ClientEndpointFocusTarget::Workspace(id) => {
                Some(id)
            }
            _ => None,
        },
        ClientShellAction::Endpoint { request, .. } => match request.method {
            Method::PaneFocus(pane) => Some(pane.pane_id),
            Method::WorkspaceFocus(space) => Some(space.workspace_id),
            _ => None,
        },
        _ => None,
    }
}

/// The cells of the sidebar from row `top` on.
fn sidebar_cells(frame: &FrameData, top: u16) -> Vec<Vec<crate::protocol::CellData>> {
    let rows = frame.cells.chunks(usize::from(frame.width));
    rows.skip(usize::from(top))
        .map(|row| row[..usize::from(WIDTH)].to_vec())
        .collect()
}

fn look(grouping: SpacesGroupingConfig, sort: crate::config::AgentPanelSortConfig) -> Config {
    let mut config = sidebar(grouping, sort);
    if sort == PRIORITY {
        config.ui.workspace_sort = WorkspaceSortConfig::Priority;
        config.ui.bar_style = BarStyleConfig::Color;
        config.ui.agent_panel_fold_idle = true;
    }
    config
}

#[test]
fn with_all_chosen_the_lists_are_todays_below_the_header() {
    for grouping in [PER_HOST, MERGED] {
        for sort in [SPACES, PRIORITY] {
            for lost in [false, true] {
                let mut today = window(&look(grouping, sort));
                let mut window = window(&with(look(grouping, sort), TABLES));
                for window in [&mut today, &mut window] {
                    if lost {
                        window.lose();
                        window.wait(HOLD);
                    }
                }
                let before = today.state.compose(COLS, 40).expect("frame").frame;
                assert!(today.state.hits.superspaces.area.is_empty());
                window.state.compose(COLS, 45).expect("frame");
                let rows = window.state.hits.superspaces.area.height;
                assert_eq!(rows, 5, "the title, three lines, and a blank row");
                let after = window.state.compose(COLS, 45).expect("frame").frame;
                assert!(
                    sidebar_cells(&after, rows) == sidebar_cells(&before, 0),
                    "{grouping:?} {sort:?} {lost}"
                );
                // The collapsed sidebar has no sign of it.
                for window in [&mut today, &mut window] {
                    window.state.sidebar_collapsed = true;
                }
                assert!(
                    today.draw() == window.draw(),
                    "{grouping:?} {sort:?} {lost}"
                );
            }
        }
    }
}

#[test]
fn a_project_on_two_machines_shows_its_agents_and_their_spaces_only() {
    for grouping in [PER_HOST, MERGED] {
        let mut window = window(&config(grouping));
        assert_eq!(window.agent_names().len(), 7);
        choose(&mut window, "site");
        assert_eq!(window.agent_names(), ["writer", "builder"]);
        assert_eq!(window.space_names(), ["writer", "builder"]);
        // A machine of which nothing is left has no row.
        let machines = window.state.hits.machines.len();
        assert_eq!(machines, if grouping == PER_HOST { 2 } else { 0 });
        if let Some(row) = window.machine_row() {
            assert!(row.starts_with(" ▾ Lab (1) "), "{row}");
        }
        choose(&mut window, "lab");
        let lab = ["asker", "builder", "waiter", "resting"];
        assert_eq!(window.agent_names(), lab);
        // The server of a machine sorts its own list by state.
        let by_state = ["asker", "waiter", "builder", "resting"];
        let spaces = if grouping == MERGED { lab } else { by_state };
        assert_eq!(window.space_names(), spaces);
        choose(&mut window, "all");
        assert_eq!(window.agent_names().len(), 7);
    }
}

#[test]
fn the_numbers_and_the_keys_go_by_what_is_listed() {
    let mut window = window(&config(MERGED));
    choose(&mut window, "site");
    for (index, name) in ["writer", "builder"].into_iter().enumerate() {
        let frame = window.draw();
        let number = (index + 1).to_string();
        for row in [window.agent(name), window.space(name)] {
            assert!(text(&frame, row).contains(&number), "{name}");
        }
        assert_eq!(
            goal(key(&mut window, KeybindAction::FocusAgent(index))).as_deref(),
            Some(name)
        );
        assert_eq!(
            goal(key(&mut window, KeybindAction::SwitchWorkspace(index))),
            Some(format!("space_{name}"))
        );
    }
    assert!(goal(key(&mut window, KeybindAction::FocusAgent(2))).is_none());
    assert!(goal(key(&mut window, KeybindAction::SwitchWorkspace(2))).is_none());
    // From a pane outside of it a step goes to the first or the last one.
    let next = goal(key(&mut window, KeybindAction::NextAgent));
    assert_eq!(next.as_deref(), Some("writer"));
    let previous = goal(key(&mut window, KeybindAction::PreviousAgent));
    assert_eq!(previous.as_deref(), Some("builder"));
    let next = goal(key(&mut window, KeybindAction::NextWorkspace));
    assert_eq!(next.as_deref(), Some("space_writer"));
}

#[test]
fn the_keys_of_one_machine_follow_too() {
    // Per machine the numbers are those of the active one.
    let mut window = window(&config(PER_HOST));
    choose(&mut window, "site");
    let first = goal(key(&mut window, KeybindAction::SwitchWorkspace(0)));
    assert_eq!(first.as_deref(), Some("space_writer"));
    assert!(goal(key(&mut window, KeybindAction::SwitchWorkspace(1))).is_none());

    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config(PER_HOST)));
    state.set_snapshot(Box::new(here()));
    state.set_pane_surface(surface());
    state.choose_superspace(Some(0), &mut ClientShellInput::default());
    state.compose(COLS, ROWS).expect("frame");
    let agents = state.hits.agents.iter().map(|(_, id)| id.as_str());
    assert_eq!(agents.collect::<Vec<_>>(), ["writer"]);
    let spaces = state.hits.workspaces.iter();
    let spaces = spaces.map(|hit| hit.workspace_id.as_str());
    assert_eq!(spaces.collect::<Vec<_>>(), ["space_writer"]);
    for (action, goes_to) in [
        (KeybindAction::FocusAgent(0), "writer"),
        (KeybindAction::NextAgent, "writer"),
        (KeybindAction::SwitchWorkspace(0), "space_writer"),
    ] {
        let mut outcome = ClientShellInput::default();
        state.record_binding(KeybindMatch::Action(action), &mut outcome);
        let action = outcome.actions.into_iter().next();
        assert_eq!(goal(action).as_deref(), Some(goes_to));
    }
    // Nothing in it: both lists say so.
    state.choose_superspace(Some(1), &mut ClientShellInput::default());
    let rows = frame_rows(&state.compose(COLS, ROWS).expect("frame").frame);
    assert!(rows.iter().any(|row| row.starts_with(" no spaces here")));
    assert!(rows.iter().any(|row| row.starts_with(" no agents here")));
}

#[test]
fn a_line_says_how_many_agents_there_are_and_who_waits() {
    let mut window = window(&config(MERGED));
    assert_eq!(
        header(&mut window),
        [
            " ▾ superspaces (2)            + add",
            " › all [7]                      ● 1",
            "   site [2]",
            "   lab [4]                      ● 1",
        ]
    );
    // The open pane is not in this one.
    choose(&mut window, "site");
    assert_eq!(
        header(&mut window),
        [
            " ▾ superspaces (2)            + add",
            " ◆ all [7]                      ● 1",
            " › site [2]",
            "   lab [4]                      ● 1",
        ]
    );
    // What was true of an agent that is away says nothing about now.
    window.lose();
    window.wait(HOLD);
    assert_eq!(
        header(&mut window)[1..],
        [
            " ◆ all [7]                   4 away",
            " › site [2]                  1 away",
            "   lab [4]                   4 away",
        ]
    );
    assert_eq!(window.agent_names(), ["writer", "builder"]);
    let frame = window.draw();
    assert!(dim(&frame, window.agent("builder")));
    choose(&mut window, "lab");
    assert_eq!(window.agent_names().len(), 4, "its ghosts are members");
}

#[test]
fn the_folded_header_shows_who_waits_elsewhere() {
    let mut window = window(&config(PER_HOST));
    window
        .state
        .toggle_superspaces(&mut ClientShellInput::default());
    assert_eq!(header(&mut window), [" ▸ all [7]"]);
    choose(&mut window, "site");
    assert_eq!(header(&mut window), [" ▸ site [2]           ● 1 elsewhere"]);
    let mut snapshot = there();
    snapshot.revision += 1;
    snapshot.agents[0].agent_status = AgentStatus::Working;
    window.back(snapshot);
    assert_eq!(header(&mut window), [" ▸ site [2]"]);
    choose(&mut window, "lab");
    assert_eq!(header(&mut window), [" ▸ lab [4]"]);
    // It keeps the number in a narrow sidebar.
    choose(&mut window, "site");
    let mut snapshot = there();
    snapshot.revision += 2;
    window.back(snapshot);
    window.state.sidebar_width = 26;
    assert_eq!(header(&mut window), [" ▸ site [2] ● 1 elsewhere"]);
    window.state.sidebar_width = 18;
    assert_eq!(header(&mut window), [" ▸ site [2]   ● 1"]);
}

/// The name goes first, and its number never (fork issue 700).
#[test]
fn a_long_name_is_cut_before_its_number() {
    let long = TABLES.replace("\"site\"", "\"a very long name of a project\"");
    let mut window = window(&with(sidebar(PER_HOST, SPACES), &long));
    choose(&mut window, "a very long name of a project");
    window.state.sidebar_width = 30;
    let open = header(&mut window);
    assert!(open[2].starts_with(" › a very long name"), "{open:?}");
    assert!(open[2].ends_with("… [2]"), "{open:?}");
    window
        .state
        .toggle_superspaces(&mut ClientShellInput::default());
    for (width, name) in [(30, "… [2]"), (22, "… [2]"), (18, "… [2]")] {
        window.state.sidebar_width = width;
        let row = header(&mut window).remove(0);
        assert!(row.contains(name) && row.contains("● 1"), "{width}: {row}");
    }
}

#[test]
fn choosing_moves_starts_and_stops_nothing() {
    let mut window = window(&config(MERGED));
    let before = window.draw();
    let open = |frame: &FrameData| {
        let rows = frame.cells.chunks(usize::from(frame.width));
        rows.map(|row| row[usize::from(WIDTH)..].to_vec())
            .collect::<Vec<_>>()
    };
    let snapshot = window.state.snapshot.clone();
    for name in ["site", "lab", "all"] {
        let outcome = choose(&mut window, name);
        assert!(outcome.actions.is_empty() && !outcome.resize);
        let frame = window.draw();
        assert!(open(&frame) == open(&before), "the open pane stays: {name}");
        assert!(window.state.snapshot == snapshot);
    }
}

#[test]
fn an_agent_joins_and_leaves_by_itself() {
    let mut window = window(&config(MERGED));
    choose(&mut window, "site");
    let mut agents = LAB.to_vec();
    agents.push(("helper", AgentStatus::Working, 9));
    let mut snapshot = placed(
        lab("boot-2", &agents),
        &[
            ("asker", "/home/dev/dev/site"),
            ("builder", "/home/dev/other"),
            ("helper", "/home/dev/dev/site/api"),
        ],
    );
    snapshot.revision += 1;
    window.back(snapshot);
    assert_eq!(window.agent_names(), ["writer", "asker", "helper"]);
    assert_eq!(
        header(&mut window)[2],
        " › site [3]                     ● 1"
    );
}

#[test]
fn turned_off_by_a_reload_everything_shows_again() {
    let on = config(PER_HOST);
    let mut off = config(PER_HOST);
    off.ui.superspaces = false;
    let mut window = window(&off);
    let today = window.draw();
    let reload = |window: &mut Window, config: &Config| {
        let diagnostics = window.state.config.apply_live_config(config, &[], &[]);
        assert!(diagnostics.is_empty());
        window.state.refresh_superspaces();
    };
    reload(&mut window, &on);
    choose(&mut window, "site");
    assert_eq!(window.agent_names(), ["writer", "builder"]);
    reload(&mut window, &off);
    assert!(window.draw() == today);
    // On again it is as the person left it.
    reload(&mut window, &on);
    assert_eq!(window.agent_names(), ["writer", "builder"]);
    // A superspace that is gone from the file hides nothing.
    let renamed = TABLES.replace("\"site\"", "\"pages\"");
    reload(&mut window, &with(sidebar(PER_HOST, SPACES), &renamed));
    assert_eq!(window.agent_names().len(), 7);
    // With a table that cannot be read, the reload says so.
    let bad = with(
        sidebar(PER_HOST, SPACES),
        "[[superspaces]]\nname = \"x\"\nfolders = \"/srv\"",
    );
    let diagnostics = window.state.config.apply_live_config(&bad, &[], &[]);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    window.state.refresh_superspaces();
    assert_eq!(window.agent_names().len(), 7);
}

#[test]
fn a_new_window_has_the_choice_of_the_last_one() {
    let path = std::env::temp_dir().join(format!(
        "herdr-superspace-preference-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let start = |config: &Config| {
        start(ClientShellConfig::from_config(config).with_preferences_path(path.clone()))
    };
    let on = config(MERGED);
    let mut first = start(&on);
    choose(&mut first, "site");
    first
        .state
        .toggle_superspaces(&mut ClientShellInput::default());
    let mut second = start(&on);
    assert_eq!(second.agent_names(), ["writer", "builder"]);
    assert_eq!(header(&mut second).len(), 1);

    // A window without the feature lists everything and leaves the choice alone.
    let mut without = start(&sidebar(MERGED, SPACES));
    assert_eq!(without.agent_names().len(), 7);
    without
        .state
        .persist_chrome_preferences(&mut ClientShellInput::default());
    assert_eq!(start(&on).agent_names(), ["writer", "builder"]);
    choose(&mut second, "all");
    assert_eq!(start(&on).agent_names().len(), 7);
    std::fs::remove_file(path).expect("remove preferences");
}

/// `snapshot` with the space of `agent` named `hub`, which is number 0 when pinned.
fn with_hub(mut snapshot: ClientShellSnapshot, agent: &str, pinned: bool) -> ClientShellSnapshot {
    let id = format!("space_{agent}");
    let mut spaces = snapshot.workspaces.iter_mut();
    let space = spaces.find(|space| space.workspace_id == id);
    space.expect("space").label = "hub".into();
    let facts = snapshot.resource_facts.as_mut().expect("facts");
    facts.workspace_pins = pinned.then(|| [(id, 1)].into_iter().collect());
    snapshot
}

/// This machine and `Lab` have a `hub`, `Studio` has none.
fn hubs(grouping: SpacesGroupingConfig) -> Window {
    let more = r#"
[[superspaces]]
name = "studio"
machine = ["studio"]

[[superspaces]]
name = "both"
machine = ["lab", "local"]
"#;
    let mut config = with(sidebar(grouping, SPACES), &format!("{TABLES}{more}"));
    config.ui.sidebar.spaces.zero = Some("hub".into());
    let mut window = window(&config);
    let mine = with_hub(here(), "reviewer", true);
    window.state.set_snapshot(Box::new(mine));
    let mut far = with_hub(there(), "asker", true);
    far.revision += 1;
    window.back(far);
    window
}

fn zero(window: &Window) -> Option<String> {
    window.state.zero_space().map(|(_, space)| space)
}

/// Every machine can have the space with number 0 (fork issue 702).
#[test]
fn number_zero_is_that_of_the_chosen_superspace() {
    let mut window = hubs(MERGED);
    let number = KeybindAction::SwitchWorkspace(crate::config::ZERO_SPACE_INDEX);
    for (name, first, all) in [
        ("all", Some("space_reviewer"), 7),
        ("lab", Some("space_asker"), 4),
        // The first machine has it. The other one is a space like any other there.
        ("both", Some("space_reviewer"), 6),
        // A project has no machine, so that of this one is its guest.
        ("site", Some("space_reviewer"), 3),
        ("studio", None, 1),
    ] {
        choose(&mut window, name);
        assert_eq!(zero(&window).as_deref(), first, "{name}");
        let went = goal(key(&mut window, number));
        assert_eq!(went.as_deref(), first, "{name}");
        let spaces = window.space_names();
        assert_eq!(spaces.len(), all, "{name}: {spaces:?}");
        let first = first.map_or("painter", |space| &space["space_".len()..]);
        assert_eq!(spaces[0], first, "{name}: {spaces:?}");
    }
    // Without a pin it is no number 0, and nobody else's takes its place.
    let mut unpinned = with_hub(there(), "asker", false);
    unpinned.revision += 5;
    window.back(unpinned);
    choose(&mut window, "lab");
    assert_eq!(zero(&window), None);
    assert_eq!(window.space_names().len(), 4);
}

#[test]
fn one_list_per_machine_has_no_row_for_a_number_zero_from_elsewhere() {
    let mut window = hubs(PER_HOST);
    window.draw();
    assert_eq!(window.state.hits.machines.len(), 3);
    choose(&mut window, "lab");
    assert_eq!(window.space_names()[0], "asker");
    assert_eq!(window.space_names().len(), 4);
    window.draw();
    assert_eq!(window.state.hits.machines.len(), 1);
    // The guest of a project keeps the row of its machine.
    choose(&mut window, "site");
    assert_eq!(zero(&window).as_deref(), Some("space_reviewer"));
}

#[test]
fn number_zero_does_not_jump_to_another_machine_when_its_own_is_away() {
    let mut window = hubs(MERGED);
    window.state.config.workspace_sort = WorkspaceSortConfig::Priority;
    choose(&mut window, "lab");
    window.lose();
    window.wait(HOLD);
    assert_eq!(zero(&window).as_deref(), Some("space_asker"));
    window.wait(crate::client::shell::ghosts::SINK);
    assert_eq!(zero(&window), None);
    assert_eq!(window.space_names()[0], "asker", "first of its own list");
    assert_eq!(window.space_names().len(), 4);
}

/// The load in the top bar is of the machine of the open pane.
#[test]
fn the_status_entries_lead_to_the_number_zero_of_the_open_pane() {
    let mut window = hubs(MERGED);
    let status = |window: &Window| window.state.status_zero_space().map(|(_, space)| space);
    choose(&mut window, "lab");
    assert_eq!(zero(&window).as_deref(), Some("space_asker"));
    assert_eq!(status(&window).as_deref(), Some("space_reviewer"));
    // This machine has none any more: the one of the list.
    let mut mine = with_hub(here(), "reviewer", false);
    mine.revision += 5;
    window.state.set_snapshot(Box::new(mine));
    assert_eq!(status(&window).as_deref(), Some("space_asker"));
}

#[test]
fn the_narrow_layout_lists_everything() {
    let mut off = config(MERGED);
    off.ui.superspaces = false;
    let mut today = window(&off);
    let mut window = window(&config(MERGED));
    choose(&mut window, "site");
    for mode in [ClientShellMode::Terminal, ClientShellMode::Navigate] {
        for window in [&mut today, &mut window] {
            window.state.mode = mode;
        }
        let narrow = |window: &mut Window| {
            window.state.compose(40, 30).expect("frame");
            window.state.compose(40, 30).expect("frame").frame
        };
        assert!(narrow(&mut window) == narrow(&mut today), "{mode:?}");
    }
    assert_eq!(window.state.lists().numbered_agents().len(), 7);
}

#[test]
fn the_header_takes_clicks() {
    let mut window = window(&config(MERGED));
    window.draw();
    let site = window.state.hits.superspaces.lines[1].0;
    let went = goal(click(&mut window, site).actions.into_iter().next());
    assert_eq!(went.as_deref(), Some("writer"));
    assert_eq!(window.agent_names(), ["writer", "builder"]);
    let fold = window.state.hits.superspaces.fold;
    click(&mut window, fold);
    assert_eq!(header(&mut window).len(), 1);
    let fold = window.state.hits.superspaces.fold;
    click(&mut window, fold);
    assert_eq!(header(&mut window).len(), 4);
    let all = window.state.hits.superspaces.lines[0].0;
    click(&mut window, all);
    assert_eq!(window.agent_names().len(), 7);

    // Two quick clicks on one line leave only that one, and a click on it opens the list.
    for (place, name) in [(1, "site"), (0, "all")] {
        window.draw();
        let line = window.state.hits.superspaces.lines[place].0;
        click(&mut window, line);
        click(&mut window, line);
        let folded = header(&mut window);
        assert_eq!(folded.len(), 1, "{folded:?}");
        assert!(folded[0].contains(name), "{folded:?}");
        let fold = window.state.hits.superspaces.fold;
        click(&mut window, fold);
        assert_eq!(header(&mut window).len(), 4);
    }
    // Clicks on two lines are two choices, and so is a slow second click.
    let [all, site] = [0, 1].map(|line| window.state.hits.superspaces.lines[line].0);
    click(&mut window, all);
    click(&mut window, site);
    assert_eq!(header(&mut window).len(), 4);
    assert_eq!(window.agent_names(), ["writer", "builder"]);
    let last = window.state.config.superspaces.last_click.as_mut();
    last.expect("a click").1 -= std::time::Duration::from_millis(400);
    click(&mut window, site);
    assert_eq!(header(&mut window).len(), 4);
    click(&mut window, all);

    // The line between the lists follows the pointer below the header.
    window.draw();
    let divider = window.state.hits.sidebar_section_divider;
    click(&mut window, divider);
    window.draw();
    assert_eq!(window.state.hits.sidebar_section_divider, divider);

    // Without the mouse there is nothing to hit.
    window.state.config.mouse_capture = false;
    window.draw();
    assert!(window.state.hits.superspaces.lines.is_empty());
}

#[test]
fn the_collapsed_sidebar_says_that_it_is_filtered() {
    let mut window = window(&config(PER_HOST));
    choose(&mut window, "site");
    window.state.sidebar_collapsed = true;
    let frame = window.draw();
    let row = window.state.hits.superspaces.unfold;
    let shown = text(&frame, row);
    let blocked = window.state.config.state_icon(AgentStatus::Blocked);
    assert_eq!(shown, format!("›s{blocked}"));
    let agents = window.agents().into_iter().map(|(_, name)| name);
    assert_eq!(agents.collect::<Vec<_>>(), ["writer", "builder"]);
    assert!(click(&mut window, row).resize);
    assert!(!window.state.sidebar_collapsed);
}

#[test]
fn many_superspaces_come_in_pages() {
    let tables = (0..12)
        .map(|at| format!("[[superspaces]]\nname = \"project {at}\"\nfolder = \"/srv/{at}\"\n"));
    let config = with(sidebar(MERGED, SPACES), &tables.collect::<String>());
    let mut window = window(&config);
    let draw = |window: &mut Window| {
        let frame = window.state.compose(COLS, 30).expect("frame").frame;
        let hits = &window.state.hits.superspaces;
        assert!(hits.area.height <= 12);
        let rows = text(&frame, hits.area);
        let last = rows.trim_end().lines().last().map(str::to_owned);
        let places = hits.lines.iter().map(|(_, place)| *place);
        (places.collect::<Vec<_>>(), last.expect("row"))
    };
    let page = |places: std::ops::Range<usize>| {
        let places = places.map(Some);
        std::iter::once(None).chain(places).collect::<Vec<_>>()
    };
    assert_eq!(draw(&mut window), (page(0..8), "   ↓ more (4)".to_owned()));
    let more = window.state.hits.superspaces.more.expect("more").0;
    click(&mut window, more);
    assert_eq!(draw(&mut window), (page(8..12), "   ↓ more (8)".to_owned()));
    let more = window.state.hits.superspaces.more.expect("more").0;
    click(&mut window, more);
    assert_eq!(draw(&mut window).0, page(0..8));

    // A new window starts with the page of the chosen one.
    let mut other = self::window(&config);
    choose(&mut other, "project 11");
    assert_eq!(draw(&mut other).0, page(8..12));
    // Too low for lines, it is folded.
    other.state.compose(COLS, 9).expect("frame");
    assert_eq!(other.state.hits.superspaces.area.height, 1);
}

#[test]
fn a_search_finds_what_the_superspace_does_not_hold() {
    let mut config = config(MERGED);
    config.ui.sidebar_search = true;
    let mut window = window(&config);
    choose(&mut window, "site");
    window.draw();
    window.state.handle_input_bytes(b"\x02\x0b");
    assert!(window.state.sidebar_search().is_some());
    window.state.handle_input_bytes(b"painter");
    assert_eq!(window.agent_names(), ["painter"]);
    assert_eq!(window.space_names(), ["painter"]);
    let frame = window.draw();
    let row = text(&frame, window.agent("painter"));
    assert!(!row.contains(char::is_numeric), "no key reaches it: {row}");
}

#[test]
fn without_a_table_there_is_one_for_each_machine() {
    let mut window = window(&with(sidebar(PER_HOST, SPACES), ""));
    let names = |window: &mut Window| {
        let rows = header(window).into_iter().skip(1);
        rows.map(|row| row[4..].split(' ').next().unwrap_or("").to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(header(&mut window)[2], "   Local [2]");
    assert_eq!(names(&mut window).len(), 4);
    choose(&mut window, "Lab");
    assert_eq!(window.agent_names().len(), 4);
    assert_eq!(window.state.hits.machines.len(), 1);
    // A machine that never answered is there all the same.
    let id = window.lab.clone();
    window.state.retire_endpoint(&id);
    assert_eq!(names(&mut window).len(), 3, "it is switched off");
    assert_eq!(window.agent_names().len(), 3);
}

#[test]
fn the_members_are_worked_out_when_something_changes_and_not_by_a_draw() {
    let mut window = window(&config(MERGED));
    choose(&mut window, "site");
    window.draw();
    MADE.set(0);
    window.draw();
    window.agent_names();
    choose(&mut window, "lab");
    key(&mut window, KeybindAction::NextAgent);
    window.wait(secs(1));
    assert_eq!(MADE.take(), 0);
    let mut snapshot = there();
    snapshot.revision += 1;
    window.back(snapshot);
    assert_eq!(
        MADE.take(),
        2,
        "the agents of one machine, and those that stopped"
    );
}

#[test]
fn a_group_of_worktrees_keeps_its_head() {
    let mut window = window(&with(
        sidebar(PER_HOST, SPACES),
        "[[superspaces]]\nname = \"fix\"\nfolder = \"/work/fix\"",
    ));
    let agents = [
        ("main", AgentStatus::Idle, 1),
        ("fix", AgentStatus::Idle, 2),
        ("other", AgentStatus::Idle, 3),
    ];
    let folders = [
        ("main", "/work/site"),
        ("fix", "/work/fix"),
        ("other", "/work/other"),
    ];
    let mut snapshot = placed(machine("boot-2", &agents, ""), &folders);
    snapshot.revision += 5;
    for (index, workspace) in snapshot.workspaces.iter_mut().enumerate() {
        workspace.worktree = Some(crate::protocol::ClientShellWorktree {
            key: "/work/site/.git".into(),
            label: "site".into(),
            is_linked_worktree: index > 0,
        });
    }
    window.back(snapshot);
    choose(&mut window, "fix");
    assert_eq!(window.agent_names(), ["fix"]);
    assert_eq!(window.space_names(), ["main", "fix"]);
    let id = window.lab.clone();
    window
        .state
        .toggle_collapsed_group(&id, "/work/site/.git".into());
    assert_eq!(window.space_names(), ["main"]);
    // The title has the hidden one too, as it does for `all`.
    let rows = frame_rows(&window.draw());
    assert!(rows.iter().any(|row| row.contains("Lab (2)")), "{rows:#?}");
}
