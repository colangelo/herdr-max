//! The search field on top of the sidebar (fork issue 547).

use super::background_order::machine;
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::client::shell::search_use::UseKey;
use crate::config::{BarStyleConfig, SidebarCollapsedModeConfig, SpacesGroupingConfig};

const COLS: u16 = 100;
const ROWS: u16 = 24;
/// `prefix+ctrl+k` as a legacy terminal sends it.
const OPEN: &[u8] = b"\x02\x0b";
const DOWN: &[u8] = b"\x1b[B";
const UP: &[u8] = b"\x1b[A";

/// `machine` with its spaces in their own order.
fn in_order(boot: &str, agents: &[(&str, AgentStatus, u64)]) -> ClientShellSnapshot {
    let mut snapshot = machine(boot, agents, "");
    if let Some(facts) = snapshot.resource_facts.as_mut() {
        facts.workspace_sort = Some("manual".into());
    }
    for workspace in &mut snapshot.workspaces {
        workspace.branch = None;
        workspace.new_workspace_cwd = format!("/work/{}", workspace.label);
    }
    snapshot
}

/// `direction`, `herdr-core` and `infra`, each with one agent of its name.
/// `infra` has a title and a folder that name other spaces.
fn local() -> ClientShellSnapshot {
    let mut snapshot = in_order(
        "boot-1",
        &[
            ("direction", AgentStatus::Idle, 1),
            ("herdr-core", AgentStatus::Working, 2),
            ("infra", AgentStatus::Blocked, 3),
        ],
    );
    snapshot.agents[2].title = Some("notes for herdr".into());
    snapshot
}

fn config(always: bool) -> Config {
    let mut config = Config::default();
    config.ui.sidebar_search = always;
    config.ui.sidebar_width = 40;
    config.ui.sidebar_max_width = 60;
    config
}

fn state_of(config: &Config, snapshot: ClientShellSnapshot) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
    state.set_snapshot(Box::new(snapshot));
    state.set_pane_surface(surface());
    state.compose(COLS, ROWS).expect("frame");
    state
}

fn one(always: bool) -> ClientShellState {
    state_of(&config(always), local())
}

/// Local plus the machine `Build`, which has `build-herdr` and `direction`.
fn two(grouping: SpacesGroupingConfig) -> (ClientShellState, ClientEndpointId) {
    let mut config = config(false);
    config.ui.spaces_grouping = grouping;
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profile = SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").expect("id"),
        label: "Build".into(),
        target: "dev@build.example".into(),
        session: "agents".into(),
        enabled: true,
    };
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    state.set_snapshot(Box::new(local()));
    state.set_pane_surface(surface());
    let snapshot = in_order(
        "remote-boot",
        &[
            ("build-herdr", AgentStatus::Idle, 1),
            ("direction", AgentStatus::Idle, 2),
        ],
    );
    state.set_endpoint_snapshot(&remote, Box::new(snapshot));
    state.compose(COLS, ROWS).expect("frame");
    (state, remote)
}

fn draw(state: &mut ClientShellState) -> FrameData {
    state.compose(COLS, ROWS).expect("frame").frame
}

/// The sidebar's rows without its border, trailing blanks cut.
fn sidebar(state: &mut ClientShellState) -> Vec<String> {
    let width = usize::from(state.layout(COLS, ROWS).sidebar.width) - 1;
    frame_rows(&draw(state))
        .iter()
        .map(|row| {
            let cells = row.chars().take(width).collect::<String>();
            cells.trim_end().to_owned()
        })
        .collect()
}

fn spaces(state: &mut ClientShellState) -> Vec<String> {
    draw(state);
    state
        .hits
        .workspaces
        .iter()
        .map(|hit| match &hit.endpoint_id {
            ClientEndpointId::Local => hit.workspace_id.clone(),
            _ => format!("Build:{}", hit.workspace_id),
        })
        .collect()
}

fn agents(state: &mut ClientShellState) -> Vec<String> {
    draw(state);
    let hits = &state.hits;
    let several = hits.endpoint_agents.iter().map(|(_, endpoint, id)| {
        if endpoint.is_local() {
            id.clone()
        } else {
            format!("Build:{id}")
        }
    });
    several
        .chain(hits.agents.iter().map(|(_, id)| id.clone()))
        .collect()
}

fn keys(state: &mut ClientShellState, bytes: &[u8]) -> ClientShellInput {
    let outcome = state.handle_input_bytes(bytes);
    assert!(outcome.requests.is_empty(), "a key reached the pane");
    outcome
}

fn click(state: &mut ClientShellState, rect: Rect) -> ClientShellInput {
    mouse(state, MouseEventKind::Down(MouseButton::Left), rect)
}

fn mouse(state: &mut ClientShellState, kind: MouseEventKind, rect: Rect) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind,
        column: rect.x + rect.width.min(5) - 1,
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })])
}

fn open(state: &ClientShellState) -> bool {
    state.sidebar_search().is_some()
}

/// The space or pane the outcome focuses on the active machine.
fn focused(outcome: &ClientShellInput) -> Vec<String> {
    outcome
        .actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => match &request.method {
                crate::api::schema::Method::WorkspaceFocus(target) => {
                    Some(target.workspace_id.clone())
                }
                crate::api::schema::Method::PaneFocus(target) => Some(target.pane_id.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The id of the drawn row that has the selection's background.
fn selected(state: &mut ClientShellState) -> Vec<String> {
    let frame = draw(state);
    let background = crate::protocol::color_to_u32(
        super::super::sidebar::workspace_selection_background(&state.config.palette),
    );
    let marked = |rect: Rect| {
        let index = usize::from(rect.y) * usize::from(frame.width) + usize::from(rect.right() - 1);
        frame.cells[index].bg == background
    };
    let hits = &state.hits;
    hits.workspaces
        .iter()
        .map(|hit| (hit.rect, &hit.workspace_id))
        .chain(hits.agents.iter().map(|(rect, id)| (*rect, id)))
        .chain(hits.endpoint_agents.iter().map(|(rect, _, id)| (*rect, id)))
        .filter(|(rect, _)| marked(*rect))
        .map(|(_, id)| id.clone())
        .collect()
}

// R1

#[test]
fn the_row_shows_with_the_setting_or_while_in_use() {
    let mut off = one(false);
    let before = draw(&mut off);
    let plain = sidebar(&mut off);
    let (toggle, divider) = (off.hits.sidebar_toggle, off.hits.sidebar_section_divider);
    assert_eq!(off.hits.sidebar_search, Rect::default());
    assert_eq!(plain[0], " spaces (3)");

    let mut on = one(true);
    let rows = sidebar(&mut on);
    assert_eq!(rows[0], " ⌕ search");
    assert_eq!(rows[1], " spaces (3)");
    assert_eq!(on.hits.sidebar_search, Rect::new(0, 0, 39, 1));
    assert_eq!(on.hits.sidebar_toggle, toggle);
    // 24 rows split at 12, 23 rows under the field at 1 + 12.
    assert_eq!((divider.y, on.hits.sidebar_section_divider.y), (12, 13));
    let frame = draw(&mut on);
    assert_eq!(
        frame.cells[1].fg,
        crate::protocol::color_to_u32(on.config.palette.overlay0),
        "dim when not in use"
    );

    keys(&mut off, OPEN);
    let frame = draw(&mut off);
    assert_eq!(sidebar(&mut off), rows, "the same rows while in use");
    assert_eq!(
        frame.cells[1].fg,
        crate::protocol::color_to_u32(off.config.palette.accent)
    );
    let cursor = frame.cursor.as_ref().expect("the caret is in the field");
    assert_eq!((cursor.x, cursor.y), (3, 0));

    // Closed again, the frame is what it was.
    keys(&mut off, b"\x1b");
    let after = draw(&mut off);
    assert_eq!(after.cells, before.cells);
    assert_eq!(after.cursor, before.cursor);
}

#[test]
fn the_section_divider_follows_the_pointer_under_the_field() {
    for always in [false, true] {
        let mut state = one(always);
        let divider = state.hits.sidebar_section_divider;
        mouse(&mut state, MouseEventKind::Down(MouseButton::Left), divider);
        let to = Rect { y: 16, ..divider };
        mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), to);
        draw(&mut state);
        assert_eq!(state.hits.sidebar_section_divider.y, 16, "{always}");
    }
}

#[test]
fn the_field_leaves_the_panes_and_their_fast_path_alone() {
    let mut state = one(false);
    let before = draw(&mut state);
    keys(&mut state, OPEN);
    keys(&mut state, b"herdr");
    let frame = draw(&mut state);
    let pane = state.layout(COLS, ROWS).pane_surface;
    for y in pane.y..pane.bottom() {
        let start = usize::from(y) * usize::from(COLS);
        let row = start + usize::from(pane.x)..start + usize::from(pane.right());
        assert_eq!(frame.cells[row.clone()], before.cells[row]);
    }

    let caret = frame.cursor.clone();
    let mut cells = frame.cells[..4].to_vec();
    for cell in &mut cells {
        cell.symbol = "z".into();
    }
    let snapshot = state.snapshot.as_deref().expect("snapshot");
    let outcome = state.apply_pane_surface_patch(crate::protocol::PaneSurfacePatch {
        boot_id: snapshot.boot_id.clone(),
        projection_revision: snapshot.revision,
        base_surface_revision: 1,
        surface_revision: 2,
        rows: vec![crate::protocol::PaneSurfacePatchRow { x: 0, y: 0, cells }],
        panes: surface().panes,
        cursor: None,
    });
    let ClientPaneSurfacePatchOutcome::Applied(Some(patch)) = outcome else {
        panic!("pane output does not redraw the sidebar while the field is in use");
    };
    assert_eq!(patch.cursor, caret, "the caret stays in the field");
}

// R2

#[test]
fn the_key_focuses_the_field_and_opens_go_to_without_room() {
    let mut state = one(false);
    keys(&mut state, OPEN);
    assert!(open(&state));
    assert_eq!(state.mode, ClientShellMode::Terminal);

    for mode in [
        SidebarCollapsedModeConfig::Compact,
        SidebarCollapsedModeConfig::Hidden,
    ] {
        let mut state = one(true);
        state.config.sidebar_collapsed_mode = mode;
        state.sidebar_collapsed = true;
        draw(&mut state);
        assert_eq!(state.hits.sidebar_search, Rect::default());
        keys(&mut state, OPEN);
        assert!(matches!(
            state.overlay,
            Some(ClientShellOverlay::Navigator(_))
        ));
    }

    let mut state = one(true);
    state.compose(40, ROWS).expect("mobile frame");
    keys(&mut state, OPEN);
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Navigator(_))
    ));
}

#[test]
fn a_key_without_the_prefix_toggles_the_field_and_leaves_undo_to_the_pane() {
    let mut config: Config =
        toml::from_str("[keys]\nsidebar_search = [\"ctrl+/\", \"prefix+ctrl+k\"]")
            .expect("both keys parse");
    config.ui.sidebar_width = 40;
    let mut state = state_of(&config, local());
    // `ctrl+/` as the kitty keyboard protocol sends it.
    keys(&mut state, b"\x1b[47;5u");
    assert!(open(&state));
    keys(&mut state, b"her\x1b[47;5u");
    assert!(!open(&state));
    keys(&mut state, OPEN);
    assert!(open(&state), "the prefix key works next to it");
    keys(&mut state, b"\x1b");
    state.overlay = None;
    // `ctrl+_`, which a terminal without that protocol sends for `ctrl+/` too.
    let undo = state.handle_input_bytes(b"\x1f");
    assert!(!open(&state));
    assert!(!undo.requests.is_empty(), "undo reaches the pane");
}

#[test]
fn the_key_works_from_copy_mode_and_returns_to_it() {
    let mut state = one(false);
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 9,
        viewport_rows: 2,
    });
    surface.surface_revision = 2;
    state.set_pane_surface(surface);
    draw(&mut state);
    state.handle_input_bytes(b"\x02[");
    assert_eq!(state.mode, ClientShellMode::Copy);
    keys(&mut state, OPEN);
    assert!(open(&state));
    keys(&mut state, b"infra");
    assert_eq!(spaces(&mut state), ["space_infra"]);
    keys(&mut state, b"\x1b");
    keys(&mut state, b"\x1b");
    assert!(!open(&state));
    assert_eq!(state.mode, ClientShellMode::Copy);
}

#[test]
fn a_window_that_loses_the_sidebar_goes_on_in_go_to() {
    let mut state = one(false);
    keys(&mut state, OPEN);
    keys(&mut state, b"inf");
    state.compose(40, ROWS).expect("mobile frame");
    keys(&mut state, b"r");
    let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_ref() else {
        panic!("Go to has the query");
    };
    assert_eq!(navigator.query.as_str(), "infr");
}

// R5

#[test]
fn a_query_filters_both_lists_and_an_empty_one_leaves_them() {
    let mut state = one(false);
    let listed = (spaces(&mut state), agents(&mut state));
    keys(&mut state, OPEN);
    assert_eq!((spaces(&mut state), agents(&mut state)), listed);
    keys(&mut state, b"  ");
    assert_eq!((spaces(&mut state), agents(&mut state)), listed);
    keys(&mut state, b"\x15");

    // Letters in order, and a title after a name.
    keys(&mut state, b"hcor");
    assert_eq!(spaces(&mut state), ["space_herdr-core"]);
    keys(&mut state, b"\x15herdr");
    assert_eq!(spaces(&mut state), ["space_herdr-core"]);
    assert_eq!(agents(&mut state), ["herdr-core", "infra"]);
    let rows = sidebar(&mut state);
    assert_eq!(rows[0], " ⌕ herdr");
    assert_eq!(rows[1], " spaces (1)");
    let header = usize::from(state.hits.agent_header.y);
    assert!(rows[header].starts_with(" agents [2]"), "{rows:#?}");

    // Every word has to match, in any field.
    keys(&mut state, b" notes");
    assert_eq!(spaces(&mut state), [""; 0]);
    assert_eq!(agents(&mut state), ["infra"]);
    let rows = sidebar(&mut state);
    assert_eq!(rows[1], " spaces (0)");
    assert_eq!(rows[3], " no match");
    keys(&mut state, b" zzz");
    assert_eq!(agents(&mut state), [""; 0]);
    let body = usize::from(state.hits.agent_body.y);
    assert_eq!(sidebar(&mut state)[body], " no match");
}

#[test]
fn a_color_header_counts_the_results() {
    let mut config = config(false);
    config.ui.bar_style = BarStyleConfig::Color;
    let mut state = state_of(&config, local());
    keys(&mut state, OPEN);
    keys(&mut state, b"infra");
    let rows = sidebar(&mut state);
    assert!(rows[1].starts_with(" spaces (1)  "), "{rows:#?}");
    assert_eq!(rows[1].matches(char::is_numeric).count(), 2, "one state");
}

#[test]
fn a_result_keeps_its_jump_number_and_a_collapsed_group_hides_no_match() {
    let mut snapshot = local();
    for (index, workspace) in snapshot.workspaces.iter_mut().enumerate().skip(1) {
        workspace.worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: index == 2,
        });
    }
    let mut config = config(false);
    config.ui.show_workspace_numbers = true;
    config.ui.sidebar_style = crate::config::SidebarStyleConfig::Editorial;
    let mut state = state_of(&config, snapshot);
    state.collapsed_groups.insert("repo".into());
    assert_eq!(spaces(&mut state), ["space_direction", "space_herdr-core"]);

    keys(&mut state, OPEN);
    keys(&mut state, b"herdr");
    let rows = sidebar(&mut state);
    let first = usize::from(state.hits.workspaces[0].rect.y);
    assert!(rows[first].ends_with(" 2"), "{rows:#?}");
    assert!(
        state.hits.workspaces[0].group_toggle.is_none(),
        "results are flat"
    );

    keys(&mut state, b"\x15infra");
    assert_eq!(spaces(&mut state), ["space_infra"]);
    let rows = sidebar(&mut state);
    let first = usize::from(state.hits.workspaces[0].rect.y);
    assert!(
        rows[first].ends_with("infra"),
        "no key reaches it: {rows:#?}"
    );
}

#[test]
fn an_agent_view_hides_no_match() {
    let mut snapshot = local();
    snapshot.agent_view_label = Some("mine".into());
    snapshot.agent_order = vec!["direction".into()];
    let mut state = state_of(&config(false), snapshot);
    assert_eq!(agents(&mut state), ["direction"]);
    keys(&mut state, OPEN);
    keys(&mut state, b"infra");
    assert_eq!(agents(&mut state), ["infra"]);
}

#[test]
fn two_machines_are_one_list_of_results_with_an_offline_one_last() {
    for grouping in [SpacesGroupingConfig::Merged, SpacesGroupingConfig::PerHost] {
        let (mut state, remote) = two(grouping);
        state.collapsed_endpoints.insert(remote.clone());
        keys(&mut state, OPEN);
        keys(&mut state, b"direction");
        assert_eq!(
            spaces(&mut state),
            ["space_direction", "Build:space_direction"],
            "{grouping:?}"
        );
        assert_eq!(agents(&mut state), ["direction", "Build:direction"]);
        let rows = sidebar(&mut state);
        assert_eq!(rows[1], " spaces (2)");
        assert!(rows.iter().any(|row| row.contains("Build")), "{rows:#?}");

        // `build-herdr` is the better match, but its machine is gone.
        keys(&mut state, b"\x15build");
        assert_eq!(spaces(&mut state)[0], "Build:space_build-herdr");
        keys(&mut state, b"\x15herdr");
        state.set_endpoint_status(&remote, ClientEndpointStatus::Attention);
        assert_eq!(
            spaces(&mut state),
            ["space_herdr-core", "Build:space_build-herdr"]
        );
        assert_eq!(
            agents(&mut state),
            ["herdr-core", "infra", "Build:build-herdr"]
        );
        // The selection goes past it and Enter never picks it.
        assert_eq!(selected(&mut state), ["space_herdr-core"]);
        keys(&mut state, UP);
        assert_eq!(selected(&mut state), ["infra"]);

        let offline = state.hits.workspaces[1].rect;
        let outcome = click(&mut state, offline);
        assert!(outcome.actions.is_empty(), "it cannot be opened");
        assert!(open(&state));
    }
}

#[test]
fn a_result_of_another_machine_activates_it() {
    let (mut state, remote) = two(SpacesGroupingConfig::Merged);
    keys(&mut state, OPEN);
    keys(&mut state, b"build");
    let outcome = keys(&mut state, b"\r");
    assert!(outcome.actions.iter().any(|action| matches!(
        action,
        ClientShellAction::ActivateEndpoint {
            endpoint_id,
            target: Some(ClientEndpointFocusTarget::Workspace(id)),
        } if *endpoint_id == remote && id == "space_build-herdr"
    )));
    assert!(!open(&state));
}

// R6

#[test]
fn the_keys_move_across_the_lists_and_open_the_result() {
    let mut state = one(false);
    keys(&mut state, OPEN);
    keys(&mut state, b"herdr");
    assert_eq!(selected(&mut state), ["space_herdr-core"]);
    for (key, expected) in [
        (DOWN, "herdr-core"),
        (b"\x0a", "infra"),
        (b"\x0e", "space_herdr-core"),
        (b"\x0b", "infra"),
        (b"\x10", "herdr-core"),
        (UP, "space_herdr-core"),
        (UP, "infra"),
    ] {
        keys(&mut state, key);
        assert_eq!(selected(&mut state), [expected], "{key:?}");
    }
    let outcome = keys(&mut state, b"\r");
    assert_eq!(focused(&outcome), ["infra"]);
    assert!(!open(&state));

    // The first result of a new query is selected again.
    keys(&mut state, OPEN);
    keys(&mut state, b"herdr");
    keys(&mut state, DOWN);
    keys(&mut state, b"-");
    assert_eq!(selected(&mut state), ["space_herdr-core"]);
    assert_eq!(focused(&keys(&mut state, b"\r")), ["space_herdr-core"]);
}

/// Fork issue 549.
#[test]
fn the_best_match_of_both_lists_is_selected_first() {
    let mut snapshot = local();
    snapshot.workspaces[0].new_workspace_cwd = "/work/notes/daily".into();
    let mut state = state_of(&config(false), snapshot);
    for (query, expected) in [
        // The title of an agent, and the folder of a space.
        ("notes", "infra"),
        ("for", "infra"),
        // The name of a space, and the title of an agent.
        ("herdr", "space_herdr-core"),
        // An agent matches by the name of its space too.
        ("infra", "space_infra"),
        ("infra notes", "infra"),
        ("daily", "space_direction"),
    ] {
        keys(&mut state, OPEN);
        keys(&mut state, query.as_bytes());
        assert_eq!(selected(&mut state), [expected], "{query}");
        assert_eq!(focused(&keys(&mut state, b"\r")), [expected], "{query}");
    }
    keys(&mut state, OPEN);
    keys(&mut state, b"notes");
    assert_eq!(
        spaces(&mut state),
        ["space_direction"],
        "it is there, a step up"
    );
    keys(&mut state, UP);
    assert_eq!(selected(&mut state), ["space_direction"]);
}

/// Use orders a list. Between the lists it takes more: what is opened every day
/// does not come before a name that fits better.
#[test]
fn use_alone_puts_no_agent_before_a_space() {
    let used = |state: &mut ClientShellState, key: fn(&ClientEndpointId, &str) -> UseKey, id| {
        for _ in 0..30 {
            let now = std::time::SystemTime::now();
            state
                .search_use
                .opened(key(&ClientEndpointId::Local, id), now);
        }
    };
    let mut state = one(false);
    used(&mut state, UseKey::pane, "infra");
    used(&mut state, UseKey::pane, "herdr-core");
    keys(&mut state, OPEN);
    keys(&mut state, b"herdr");
    assert_eq!(selected(&mut state), ["space_herdr-core"]);

    // A space that is used every day stays before a title that fits a little better.
    let mut snapshot = local();
    snapshot.workspaces[0].label = "footnotes".into();
    snapshot.agents[2].title = Some("daily notes".into());
    let mut state = state_of(&config(false), snapshot);
    for (days, expected) in [(0, "infra"), (30, "space_direction")] {
        if days > 0 {
            used(&mut state, UseKey::space, "space_direction");
        }
        keys(&mut state, OPEN);
        keys(&mut state, b"notes");
        assert_eq!(selected(&mut state), [expected]);
        keys(&mut state, b"\x1b\x1b");
    }
}

/// The user types the name of a space and wants the space.
#[test]
fn a_space_that_the_text_names_is_before_an_agent_with_it_in_the_title() {
    let mut snapshot = local();
    snapshot.agents[2].title = Some("direction".into());
    snapshot.workspaces[1].label = "direction-clipper".into();
    let mut state = state_of(&config(false), snapshot);
    for query in ["d", "dire", "direction"] {
        keys(&mut state, OPEN);
        keys(&mut state, query.as_bytes());
        assert_eq!(selected(&mut state), ["space_direction"], "{query}");
        keys(&mut state, b"\x1b\x1b");
    }
    // Other places are used every day: a space is first all the same.
    for _ in 0..30 {
        let now = std::time::SystemTime::now();
        for pane in ["infra", "direction"] {
            let key = UseKey::pane(&ClientEndpointId::Local, pane);
            state.search_use.opened(key, now);
        }
        let key = UseKey::space(&ClientEndpointId::Local, "space_herdr-core");
        state.search_use.opened(key, now);
    }
    keys(&mut state, OPEN);
    keys(&mut state, b"direction");
    let first = selected(&mut state).remove(0);
    assert!(first.starts_with("space_"), "{first}");
}

/// It is chosen when the text changes: no change of a list moves it under Enter.
#[test]
fn a_better_match_that_comes_later_is_not_selected() {
    let mut state = one(false);
    keys(&mut state, OPEN);
    keys(&mut state, b"herd");
    assert_eq!(selected(&mut state), ["space_herdr-core"]);
    let mut snapshot = local();
    snapshot.agents[0].name = Some("herd".into());
    snapshot.agents[0].agent_status = AgentStatus::Blocked;
    snapshot.revision = 2;
    let mut next = surface();
    next.projection_revision = 2;
    state.set_snapshot(Box::new(snapshot));
    state.set_pane_surface(next);
    assert_eq!(agents(&mut state)[0], "direction");
    assert_eq!(selected(&mut state), ["space_herdr-core"]);

    // The same text typed again takes it.
    keys(&mut state, b"\x15herd");
    assert_eq!(selected(&mut state), ["direction"]);
}

/// In the other list, after both were scrolled.
#[test]
fn the_best_match_is_scrolled_into_view() {
    let mut snapshot = many();
    snapshot.agents[15].title = Some("space needle".into());
    let mut state = state_of(&config(false), snapshot);
    keys(&mut state, OPEN);
    keys(&mut state, b"space");
    draw(&mut state);
    for _ in 0..12 {
        for body in [state.hits.workspace_body, state.hits.agent_body] {
            mouse(&mut state, MouseEventKind::ScrollDown, body);
            draw(&mut state);
        }
    }
    assert_ne!(agents(&mut state)[0], "space10");
    keys(&mut state, b" needle");
    assert_eq!(selected(&mut state), ["space25"]);

    // Also when the selected one ends, and the best is another.
    keys(&mut state, b"\x15space");
    assert_eq!(selected(&mut state), ["space_space10"]);
    for _ in 0..12 {
        let body = state.hits.workspace_body;
        mouse(&mut state, MouseEventKind::ScrollDown, body);
        draw(&mut state);
    }
    assert!(selected(&mut state).is_empty(), "scrolled out of view");
    let mut less = many();
    less.workspaces.remove(0);
    less.agents.remove(0);
    less.revision = 2;
    let mut next = surface();
    next.projection_revision = 2;
    state.set_snapshot(Box::new(less));
    state.set_pane_surface(next);
    assert_eq!(selected(&mut state), ["space_space11"]);
}

#[test]
fn an_agent_of_a_machine_that_is_gone_is_not_selected_first() {
    let (mut state, remote) = two(SpacesGroupingConfig::Merged);
    let mut snapshot = state.endpoints[1].snapshot.as_deref().expect("it").clone();
    snapshot.agents[0].title = Some("needle".into());
    snapshot.revision += 1;
    state.set_endpoint_snapshot(&remote, Box::new(snapshot));
    let mut here = local();
    here.workspaces[0].new_workspace_cwd = "/work/needle".into();
    here.revision = 2;
    let mut next = surface();
    next.projection_revision = 2;
    state.set_snapshot(Box::new(here));
    state.set_pane_surface(next);
    let agent = state.endpoints[1].snapshot.as_deref().expect("it").agents[0]
        .pane_id
        .clone();
    keys(&mut state, OPEN);
    keys(&mut state, b"needle");
    assert_eq!(selected(&mut state), [agent]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Attention);
    keys(&mut state, b"\x15needle");
    assert_eq!(selected(&mut state), ["space_direction"]);
}

/// Fork issue 564.
#[test]
fn ctrl_comma_and_period_step_through_the_agents_only() {
    // As the kitty keyboard protocol sends them.
    const PREVIOUS: &[u8] = b"\x1b[44;5u";
    const NEXT: &[u8] = b"\x1b[46;5u";
    let mut state = one(false);
    keys(&mut state, OPEN);
    keys(&mut state, b"herdr");
    assert_eq!(selected(&mut state), ["space_herdr-core"]);
    for (key, expected) in [
        (NEXT, "herdr-core"),
        (NEXT, "infra"),
        (NEXT, "herdr-core"),
        (PREVIOUS, "infra"),
        (PREVIOUS, "herdr-core"),
        (UP, "space_herdr-core"),
        (PREVIOUS, "infra"),
    ] {
        let outcome = keys(&mut state, key);
        assert!(outcome.actions.is_empty(), "nothing reaches the pane");
        assert_eq!(selected(&mut state), [expected], "{key:?}");
    }
    assert_eq!(focused(&keys(&mut state, b"\r")), ["infra"]);

    // Without the modifier they are text, and with no match nothing moves.
    keys(&mut state, OPEN);
    keys(&mut state, b"a.b,c");
    keys(&mut state, NEXT);
    keys(&mut state, PREVIOUS);
    let shown = sidebar(&mut state).join("\n");
    assert!(shown.contains("a.b,c"), "{shown}");
    assert!(selected(&mut state).is_empty());
}

#[test]
fn enter_and_esc_close_an_empty_field_and_esc_clears_first() {
    let mut state = one(false);
    keys(&mut state, OPEN);
    assert!(keys(&mut state, b"\r").actions.is_empty());
    assert!(!open(&state));

    keys(&mut state, OPEN);
    keys(&mut state, b"infra");
    keys(&mut state, b"\x1b");
    assert!(open(&state));
    assert_eq!(spaces(&mut state).len(), 3);
    keys(&mut state, b"\x1b");
    assert!(!open(&state));

    // Nothing to open: the field stays.
    keys(&mut state, OPEN);
    keys(&mut state, b"zzz");
    assert!(keys(&mut state, b"\r").actions.is_empty());
    assert!(open(&state));
}

#[test]
fn the_prefix_closes_the_field_and_paste_fills_it() {
    let mut state = one(false);
    keys(&mut state, OPEN);
    let outcome = state.handle_raw_events(vec![RawInputEvent::Paste("inf\nra".into())]);
    assert!(outcome.requests.is_empty());
    assert_eq!(spaces(&mut state), ["space_infra"], "two words");
    keys(&mut state, b"\x02");
    assert!(!open(&state));
    assert_eq!(state.mode, ClientShellMode::Prefix);
    assert!(state.holds_rows());
}

#[test]
fn a_popup_closes_the_field() {
    let mut state = one(false);
    keys(&mut state, OPEN);
    let mut popup = surface_with_popup();
    popup.surface_revision = 2;
    state.set_pane_surface(popup);
    assert!(!open(&state));
}

#[test]
fn the_selection_is_a_target_and_not_a_position() {
    let mut state = one(false);
    keys(&mut state, OPEN);
    keys(&mut state, b"herdr");
    keys(&mut state, DOWN);
    assert_eq!(selected(&mut state), ["herdr-core"]);

    // A space that comes first moves the rows, not the selection.
    let mut snapshot = local();
    let mut first = snapshot.workspaces[1].clone();
    first.workspace_id = "space_new".into();
    first.label = "herdr".into();
    snapshot.workspaces.insert(0, first);
    snapshot.revision = 2;
    let mut next = surface();
    next.projection_revision = 2;
    state.set_snapshot(Box::new(snapshot.clone()));
    state.set_pane_surface(next.clone());
    assert_eq!(selected(&mut state), ["herdr-core"]);

    // Its pane closes before the next draw: Enter opens nothing unseen.
    snapshot
        .agents
        .retain(|agent| agent.pane_id != "herdr-core");
    snapshot.revision = 3;
    next.projection_revision = 3;
    state.set_snapshot(Box::new(snapshot));
    state.set_pane_surface(next);
    assert!(keys(&mut state, b"\r").actions.is_empty());
    assert_eq!(selected(&mut state), ["space_new"]);
    assert_eq!(focused(&keys(&mut state, b"\r")), ["space_new"]);
}

/// Twenty spaces with an agent each that match `space`.
fn many() -> ClientShellSnapshot {
    let names = (10..30).map(|n| format!("space{n}")).collect::<Vec<_>>();
    let specs = names
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), AgentStatus::Idle, index as u64))
        .collect::<Vec<_>>();
    in_order("boot-1", &specs)
}

#[test]
fn the_results_scroll_on_their_own_and_follow_the_selection() {
    let mut state = state_of(&config(false), many());
    let below = state.hits.workspace_body;
    mouse(&mut state, MouseEventKind::ScrollDown, below);
    draw(&mut state);
    let scrolled = (state.workspace_scroll, state.agent_scroll);
    assert_eq!(scrolled.0, 1);

    keys(&mut state, OPEN);
    keys(&mut state, b"space");
    assert_eq!(spaces(&mut state)[0], "space_space10");
    for _ in 0..10 {
        keys(&mut state, DOWN);
    }
    assert_eq!(selected(&mut state), ["space_space20"]);
    for _ in 0..10 {
        keys(&mut state, DOWN);
    }
    assert_eq!(selected(&mut state), ["space10"], "on into the agents");

    let body = state.hits.agent_body;
    mouse(&mut state, MouseEventKind::ScrollDown, body);
    assert!(open(&state));
    assert_eq!(agents(&mut state)[0], "space11");
    keys(&mut state, b"\x1b");
    keys(&mut state, b"\x1b");
    draw(&mut state);
    assert_eq!((state.workspace_scroll, state.agent_scroll), scrolled);
}

// R7

#[test]
fn a_click_focuses_the_field_opens_a_result_or_does_what_it_does() {
    let mut state = one(true);
    let field = state.hits.sidebar_search;
    click(&mut state, field);
    assert!(open(&state));
    draw(&mut state);
    click(&mut state, field);
    assert!(open(&state), "a click on the field keeps it");

    keys(&mut state, b"herdr");
    draw(&mut state);
    let agent = state.hits.agents[1].0;
    assert_eq!(focused(&click(&mut state, agent)), ["infra"]);
    assert!(!open(&state));

    keys(&mut state, OPEN);
    keys(&mut state, b"infra");
    draw(&mut state);
    let space = state.hits.workspaces[0].rect;
    assert_eq!(focused(&click(&mut state, space)), ["space_infra"]);
    assert!(!open(&state));

    // On a pane it closes the field and focuses the pane.
    keys(&mut state, OPEN);
    draw(&mut state);
    let pane = state.hits.panes[0].rect;
    assert_eq!(focused(&click(&mut state, pane)), ["pane_1"]);
    assert!(!open(&state));

    // With an empty query a space row is the list's own: it opens on release.
    keys(&mut state, OPEN);
    draw(&mut state);
    let space = state.hits.workspaces[0].rect;
    click(&mut state, space);
    assert!(!open(&state));
    let up = mouse(&mut state, MouseEventKind::Up(MouseButton::Left), space);
    assert_eq!(focused(&up), ["space_direction"]);

    // The collapse button collapses, and the field goes with it.
    keys(&mut state, OPEN);
    keys(&mut state, b"infra");
    draw(&mut state);
    let toggle = state.hits.sidebar_toggle;
    click(&mut state, toggle);
    assert!(state.sidebar_collapsed && !open(&state));
}

// R9

#[test]
fn the_command_palette_lists_and_runs_the_action() {
    let mut state = one(false);
    state.handle_input_bytes(b"\x02:");
    let Some(ClientShellOverlay::Palette(palette)) = state.overlay.as_ref() else {
        panic!("the palette is open");
    };
    let command = palette
        .commands
        .iter()
        .find(|command| command.label == "search spaces and agents")
        .expect("the action is listed");
    assert_eq!(command.key, "prefix+ctrl+k");
    keys(&mut state, b"search spaces");
    keys(&mut state, b"\r");
    assert!(open(&state));
}

// R11

#[test]
fn a_state_keeps_the_agents_in_it_and_their_spaces_and_selects_the_agent() {
    let mut snapshot = local();
    if let Some(facts) = snapshot.resource_facts.as_mut() {
        facts.background_count = Some([("direction".to_owned(), 1)].into_iter().collect());
    }
    let mut state = state_of(&config(false), snapshot);
    keys(&mut state, OPEN);
    for (query, expected) in [
        ("@b", vec!["infra"]),
        ("@w", vec!["herdr-core"]),
        ("@bg", vec!["direction"]),
        ("@i", vec![]),
        ("@w @b core", vec!["herdr-core"]),
        ("@b core", vec![]),
        ("!@bg !@b", vec!["herdr-core"]),
    ] {
        keys(&mut state, b"\x15");
        keys(&mut state, query.as_bytes());
        let listed = expected.iter().map(|name| format!("space_{name}"));
        assert_eq!(spaces(&mut state), listed.collect::<Vec<_>>(), "{query}");
        assert_eq!(agents(&mut state), expected, "{query}");
        let first = expected.first().map(|name| (*name).to_owned());
        assert_eq!(selected(&mut state), Vec::from_iter(first), "{query}");
    }
    keys(&mut state, b"\x15@b");
    assert_eq!(focused(&keys(&mut state, b"\r")), ["infra"]);
}

#[test]
fn the_field_hints_at_the_states_and_a_lone_at_hides_nothing() {
    let mut state = one(false);
    keys(&mut state, OPEN);
    keys(&mut state, b"@");
    assert_eq!(sidebar(&mut state)[0], " ⌕ @b w d i bg");
    assert_eq!(agents(&mut state).len(), 3);
    keys(&mut state, b"w");
    assert_eq!(sidebar(&mut state)[0], " ⌕ @working");
    keys(&mut state, b"\x1b[D");
    assert_eq!(
        sidebar(&mut state)[0],
        " ⌕ @w",
        "the caret is not at the end"
    );
    keys(&mut state, b"\x1b[C");
    keys(&mut state, b" ");
    assert_eq!(sidebar(&mut state)[0], " ⌕ @w");
}
