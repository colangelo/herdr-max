//! Use counted from the focus, and Go to ranked by match and use
//! (openspec sidebar-search R4, R8).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::super::search_use::{path_beside, SearchUse, UseKey, PICK_BOOST};
use super::*;

const LOCAL: ClientEndpointId = ClientEndpointId::Local;

/// The base session with one space per `(name, folder)`, each with one pane:
/// `ws_1` holds `pane_1`, and so on.
fn spaces(spaces: &[(&str, &str)]) -> ClientShellSnapshot {
    let mut projected = snapshot();
    let workspace = projected.workspaces.remove(0);
    let tab = projected.tabs.remove(0);
    let pane = projected.panes.remove(0);
    for (index, (label, folder)) in spaces.iter().enumerate() {
        let number = index + 1;
        projected.workspaces.push(ClientShellWorkspace {
            workspace_id: format!("ws_{number}"),
            active_tab_id: format!("tab_{number}"),
            label: (*label).into(),
            number,
            focused: number == 1,
            ..workspace.clone()
        });
        projected.tabs.push(ClientShellTab {
            tab_id: format!("tab_{number}"),
            workspace_id: format!("ws_{number}"),
            focused: number == 1,
            ..tab.clone()
        });
        projected.panes.push(ClientShellPane {
            pane_id: format!("pane_{number}"),
            workspace_id: format!("ws_{number}"),
            tab_id: format!("tab_{number}"),
            cwd: Some((*folder).into()),
            foreground_cwd: Some((*folder).into()),
            focused: number == 1,
            ..pane.clone()
        });
    }
    projected
}

/// The same session one revision later, with the focus on space `number`.
fn focused(mut projected: ClientShellSnapshot, number: usize) -> ClientShellSnapshot {
    projected.revision += number as u64;
    projected.focused_workspace_id = Some(format!("ws_{number}"));
    projected.focused_tab_id = Some(format!("tab_{number}"));
    projected.focused_pane_id = Some(format!("pane_{number}"));
    projected
}

fn state_at(preferences: Option<&Path>, projected: ClientShellSnapshot) -> ClientShellState {
    let mut config = ClientShellConfig::from_config(&Config::default());
    if let Some(path) = preferences {
        config = config.with_preferences_path(path.to_owned());
    }
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state
}

fn go_to(state: &mut ClientShellState, query: &str) {
    state.open_navigator_overlay();
    let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_mut() else {
        panic!("expected the navigator");
    };
    navigator.query = query.into();
}

/// The spaces Go to lists for `query`, in order.
fn listed(state: &mut ClientShellState, query: &str) -> Vec<String> {
    go_to(state, query);
    let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_ref() else {
        panic!("expected the navigator");
    };
    render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, navigator)
        .into_iter()
        .filter_map(|row| match row.target {
            ClientNavigatorTarget::Workspace { workspace_id, .. } => Some(workspace_id),
            _ => None,
        })
        .collect()
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "herdr-search-ranking-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the test folder");
        Self(dir)
    }

    fn preferences(&self) -> PathBuf {
        self.0.join("local-1.json")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_open_counts_when_the_focus_leaves_after_three_seconds() {
    let dir = TempDir::new("focus");
    let file = path_beside(&dir.preferences());
    let session = spaces(&[("one", "/one"), ("two", "/two"), ("three", "/three")]);
    let mut state = state_at(Some(&dir.preferences()), session.clone());
    let start = SystemTime::now();
    let boost = |state: &ClientShellState, key: UseKey| state.search_use.boost("", &key, start);

    // Stepping through the list: nothing counts and nothing is written.
    state.set_snapshot(Box::new(focused(session.clone(), 2)));
    state.track_focus_use(start + Duration::from_secs(60));
    assert_eq!(state.search_use, SearchUse::default());
    assert!(!file.exists());

    // The focus rested on the second space for a minute.
    state.snapshot = Some(Box::new(focused(session.clone(), 3)));
    state.track_focus_use(start + Duration::from_secs(60));
    assert_eq!(boost(&state, UseKey::space(&LOCAL, "ws_1")), 1.0);
    assert_eq!(boost(&state, UseKey::space(&LOCAL, "ws_2")), 2.5);
    assert_eq!(boost(&state, UseKey::pane(&LOCAL, "pane_2")), 2.5);
    assert_eq!(boost(&state, UseKey::space(&LOCAL, "ws_3")), 1.0);

    // Two seconds are too few, three count.
    for (back_to, after, counted) in [(1, 62, 1.0), (3, 65, 1.0), (1, 68, 2.5)] {
        state.snapshot = Some(Box::new(focused(session.clone(), back_to)));
        state.track_focus_use(start + Duration::from_secs(after));
        assert_eq!(
            boost(&state, UseKey::space(&LOCAL, "ws_3")),
            counted,
            "after {after} seconds"
        );
    }

    // The next client starts with what was counted.
    let next = state_at(Some(&dir.preferences()), session);
    assert!(boost(&next, UseKey::space(&LOCAL, "ws_2")) > 2.4);
    assert!(boost(&next, UseKey::space(&LOCAL, "ws_1")) > 2.4);
}

#[test]
fn an_applied_snapshot_follows_the_focus() {
    let session = spaces(&[("one", "/one"), ("two", "/two")]);
    let mut state = state_at(None, session.clone());
    // As if the focus had come to the first space long ago.
    state.focus_rest = Default::default();
    state.track_focus_use(SystemTime::UNIX_EPOCH);
    state.set_snapshot(Box::new(focused(session, 2)));
    let now = SystemTime::now();
    let first = UseKey::space(&LOCAL, "ws_1");
    assert!(state.search_use.boost("", &first, now) > 2.4);
}

#[test]
fn go_to_lists_a_name_match_over_a_folder_match_that_is_used_every_day() {
    let session = spaces(&[
        ("clipper", "/dev/direction-clipper"),
        ("direction", "/dev/direction"),
    ]);
    let mut state = state_at(None, session);
    let now = SystemTime::now();
    for _ in 0..30 {
        state.search_use.opened(UseKey::space(&LOCAL, "ws_1"), now);
        state.search_use.opened(UseKey::pane(&LOCAL, "pane_1"), now);
    }
    assert_eq!(listed(&mut state, "dire"), ["ws_2", "ws_1"]);
    // Not even a pick lifts it over the name.
    let clipper = ClientNavigatorTarget::Pane {
        endpoint_id: LOCAL,
        pane_id: "pane_1".into(),
    };
    state.record_search_pick("dire", &clipper, now);
    assert_eq!(listed(&mut state, "dire"), ["ws_2", "ws_1"]);
    // Without a search the sidebar order stays, whatever is used.
    assert_eq!(listed(&mut state, ""), ["ws_1", "ws_2"]);
}

#[test]
fn go_to_orders_equal_matches_by_use_and_then_by_the_sidebar() {
    let session = spaces(&[("herdr-core", "/a"), ("herdr-web", "/b"), ("infra", "/c")]);
    let mut state = state_at(None, session);
    assert_eq!(listed(&mut state, "herdr"), ["ws_1", "ws_2"]);
    let now = SystemTime::now();
    state.search_use.opened(UseKey::space(&LOCAL, "ws_2"), now);
    assert_eq!(listed(&mut state, "herdr"), ["ws_2", "ws_1"]);
    // Letters in order find a name, and an accent does not hide one.
    assert_eq!(listed(&mut state, "hcor"), ["ws_1"]);
    assert_eq!(listed(&mut state, "ínfra"), ["ws_3"]);
}

#[test]
fn go_to_scores_a_space_by_its_best_pane_and_joins_words_across_a_pane() {
    let mut session = spaces(&[("one", "/x/review"), ("two", "/b")]);
    session.tabs[1].label = "review".into();
    session.tabs[1].custom_label = true;
    session.panes[1].label = Some("needle".into());
    let mut state = state_at(None, session);
    assert_eq!(listed(&mut state, "review"), ["ws_2", "ws_1"]);
    assert_eq!(listed(&mut state, "needle review"), ["ws_2"]);
}

/// As the field on the sidebar does (fork issue 549).
#[test]
fn go_to_joins_words_across_a_space_and_its_pane() {
    let mut session = spaces(&[("one", "/a"), ("two", "/b"), ("two", "/c")]);
    session.workspaces[1].branch = Some("fix/login".into());
    session.panes[1].label = Some("needle".into());
    session.panes[2].label = Some("thread".into());
    let mut state = state_at(None, session);
    assert_eq!(listed(&mut state, "two needle"), ["ws_2"]);
    assert_eq!(listed(&mut state, "needle login"), ["ws_2"]);
    assert_eq!(listed(&mut state, "two"), ["ws_2", "ws_3"]);
    assert_eq!(listed(&mut state, "one needle"), [""; 0]);
    assert_eq!(listed(&mut state, "two needle thread"), [""; 0]);

    // What matches without the space comes first, however good the other is, and is
    // what Enter takes.
    let mut mixed = spaces(&[("two", "/b"), ("one", "/work/needle/two")]);
    let mut weak = mixed.panes[0].clone();
    weak.pane_id = "pane_3".into();
    weak.cwd = Some("/work/needle/two".into());
    weak.foreground_cwd = None;
    mixed.panes[0].label = Some("needle".into());
    mixed.panes.push(weak);
    for pane in ["pane_1", "pane_2", "pane_3"] {
        let agent = [(pane, AgentStatus::Idle, 1)];
        let agents = super::background_order::machine("boot", &agent, "").agents;
        mixed.agents.extend(agents);
    }
    let mut state_of_both = state_at(None, mixed.clone());
    let pane = UseKey::pane(&LOCAL, "pane_1");
    for _ in 0..30 {
        state_of_both
            .search_use
            .opened(pane.clone(), SystemTime::now());
    }
    let (rows, at) = typed(&mut state_of_both, b"needle two");
    assert_eq!(rows, ["ws_1", "pane_3", "pane_1", "ws_2", "pane_2"]);
    assert_eq!(rows[at], "pane_3");
    mixed.panes.pop();
    mixed.agents.pop();
    let (rows, at) = typed(&mut state_at(None, mixed), b"needle two");
    assert_eq!(rows, ["ws_2", "pane_2", "ws_1", "pane_1"]);
    assert_eq!(rows[at], "pane_2");

    // Only the pane that has the other word is there, and Enter takes it.
    let (rows, at) = typed(&mut state, b"two needle");
    assert_eq!(rows, ["ws_2", "pane_2"]);
    assert_eq!(rows[at], "pane_2");
}

/// The rows that Go to lists for what is typed, and the one that is selected.
fn typed(state: &mut ClientShellState, query: &[u8]) -> (Vec<String>, usize) {
    state.open_navigator_overlay();
    state.handle_input_bytes(query);
    let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_ref() else {
        panic!("expected the navigator");
    };
    let rows =
        render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, navigator);
    let at = super::super::aggregate_navigation::navigator_selected_index(&rows, navigator);
    let rows = rows.into_iter().map(|row| match row.target {
        ClientNavigatorTarget::Workspace { workspace_id, .. } => workspace_id,
        ClientNavigatorTarget::Pane { pane_id, .. } => pane_id,
        _ => "another".into(),
    });
    (rows.collect(), at.expect("a selection"))
}

#[test]
fn picking_in_go_to_puts_the_target_first_the_next_time() {
    let dir = TempDir::new("pick");
    let session = spaces(&[("herdr-core", "/a"), ("herdr-web", "/b")]);
    let mut state = state_at(Some(&dir.preferences()), session.clone());
    let now = SystemTime::now();
    for _ in 0..30 {
        state.search_use.opened(UseKey::space(&LOCAL, "ws_1"), now);
        state.search_use.opened(UseKey::pane(&LOCAL, "pane_1"), now);
    }
    go_to(&mut state, "herdr");
    if let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_mut() {
        navigator.selected = Some(ClientNavigatorTarget::Pane {
            endpoint_id: LOCAL,
            pane_id: "pane_2".into(),
        });
    }
    state.accept_navigator_selection(&mut ClientShellInput::default());
    assert!(state.overlay.is_none());

    for query in ["herdr", "her"] {
        assert_eq!(listed(&mut state, query), ["ws_2", "ws_1"], "{query}");
    }
    let mut next = state_at(Some(&dir.preferences()), session);
    assert_eq!(listed(&mut next, "herdr"), ["ws_2", "ws_1"]);
    // The pane's space learned it too, for a list of spaces.
    for key in [
        UseKey::pane(&LOCAL, "pane_2"),
        UseKey::space(&LOCAL, "ws_2"),
    ] {
        assert_eq!(
            next.search_use.boost("herdr", &key, SystemTime::now()),
            PICK_BOOST
        );
    }
}

#[test]
fn go_to_without_a_query_and_the_link_picker_record_no_pick() {
    let dir = TempDir::new("no-pick");
    let session = spaces(&[("one", "/a"), ("two", "/b")]);
    let mut state = state_at(Some(&dir.preferences()), session);
    go_to(&mut state, "");
    state.accept_navigator_selection(&mut ClientShellInput::default());
    assert!(state.overlay.is_none());

    state.open_navigator_for(ClientNavigatorPurpose::TodoLink, None);
    if let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_mut() {
        navigator.query = "two".into();
    }
    state.accept_navigator_selection(&mut ClientShellInput::default());
    assert_eq!(state.search_use, SearchUse::default());
    assert!(!path_beside(&dir.preferences()).exists());
}

#[test]
fn the_field_and_go_to_put_the_same_space_first() {
    let folders = &[
        ("clipper", "/repo/direction-clipper"),
        ("direction", "/repo/pkm"),
    ];
    let mut state = state_at(None, focused(spaces(folders), 1));
    state
        .compose(100, 30)
        .expect("a client with a snapshot draws");
    let mut outcome = ClientShellInput::default();
    state.open_sidebar_search(&mut outcome);
    assert!(state.insert_sidebar_search_text("dire"));
    let first = state
        .sidebar_search()
        .and_then(|search| search.spaces().first())
        .map(|space| space.entry.index);
    assert_eq!(
        first,
        Some(1),
        "direction is named so, clipper only lives there"
    );
    state.overlay = None;
    assert_eq!(
        listed(&mut state, "dire").first().map(String::as_str),
        Some("ws_2")
    );
}

#[test]
fn a_pick_in_the_field_counts_in_go_to_too() {
    let folders = &[("lab-one", "/repo/one"), ("lab-two", "/repo/two")];
    let mut state = state_at(None, focused(spaces(folders), 1));
    assert_eq!(
        listed(&mut state, "lab").first().map(String::as_str),
        Some("ws_1")
    );
    state.overlay = None;
    state
        .compose(100, 30)
        .expect("a client with a snapshot draws");
    let mut outcome = ClientShellInput::default();
    state.open_sidebar_search(&mut outcome);
    assert!(state.insert_sidebar_search_text("lab"));
    state.handle_input_bytes(b"\x1b[B\r");
    assert!(state.overlay.is_none(), "the pick closes the field");
    assert_eq!(
        listed(&mut state, "lab").first().map(String::as_str),
        Some("ws_2")
    );
}

#[test]
fn go_to_takes_the_state_words_and_selects_the_agent() {
    let mut projected = spaces(&[("core", "/a"), ("site", "/b"), ("shell", "/c")]);
    let agents = [("1", AgentStatus::Idle, 1), ("2", AgentStatus::Blocked, 2)];
    projected.agents = super::background_order::machine("boot", &agents, "").agents;
    for agent in &mut projected.agents {
        let number = std::mem::take(&mut agent.pane_id);
        agent.pane_id = format!("pane_{number}");
        agent.workspace_id = format!("ws_{number}");
        agent.tab_id = format!("tab_{number}");
    }
    let mut state = state_at(None, projected);
    assert_eq!(listed(&mut state, "@b"), ["ws_2"]);
    assert_eq!(listed(&mut state, "!@b"), ["ws_1"], "a shell has no state");
    assert_eq!(listed(&mut state, "@b core"), [""; 0]);
    assert_eq!(listed(&mut state, "@b site"), ["ws_2"]);

    state.open_navigator_overlay();
    state.handle_input_bytes(b"@b site");
    let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_ref() else {
        panic!("expected the navigator");
    };
    let rows =
        render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, navigator);
    let at = super::super::aggregate_navigation::navigator_selected_index(&rows, navigator);
    assert!(matches!(
        &rows[at.expect("a selection")].target,
        ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_2"
    ));
}
