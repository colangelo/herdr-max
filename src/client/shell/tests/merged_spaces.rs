//! The merged spaces list (fork issue 420): order, drawing, numbers and keys.

use super::*;
use crate::api::schema::AgentStatus;
use crate::client::endpoint::{
    ClientEndpointId, ClientEndpointStatus, ProfileId, SavedSshEndpoint,
};
use crate::config::{SpaceSidebarToken, SpacesGroupingConfig, WorkspaceSortConfig};
use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};

fn profile(id: &str, label: &str) -> SavedSshEndpoint {
    SavedSshEndpoint {
        id: ProfileId::parse(id).unwrap(),
        label: label.into(),
        target: format!("dev@{}.example", label.to_lowercase()),
        session: "agents".into(),
        enabled: true,
    }
}

fn build() -> SavedSshEndpoint {
    profile("0123456789abcdef0123456789abcdef", "Build")
}

fn lab() -> SavedSshEndpoint {
    profile("fedcba9876543210fedcba9876543210", "Lab")
}

fn config(merged: bool, sort: WorkspaceSortConfig, instant: bool) -> Config {
    let mut config = Config::default();
    config.ui.spaces_grouping = if merged {
        SpacesGroupingConfig::Merged
    } else {
        SpacesGroupingConfig::PerHost
    };
    config.ui.workspace_sort = sort;
    if instant {
        config.ui.sort_motion = crate::config::SortMotionConfig::Instant;
    }
    config
}

/// One space of a synthetic machine: id, label and state.
type Spec = (&'static str, &'static str, AgentStatus);

fn machine_snapshot(boot: &str, specs: &[Spec]) -> ClientShellSnapshot {
    let mut snapshot = snapshot();
    snapshot.boot_id = boot.into();
    let template = snapshot.workspaces[0].clone();
    snapshot.workspaces = specs
        .iter()
        .enumerate()
        .map(|(index, (id, label, status))| ClientShellWorkspace {
            workspace_id: (*id).into(),
            label: (*label).into(),
            number: index + 1,
            focused: index == 0,
            agent_status: *status,
            ..template.clone()
        })
        .collect();
    let first = specs.first().map_or("ws_1", |spec| spec.0);
    snapshot.focused_workspace_id = Some(first.into());
    for tab in &mut snapshot.tabs {
        tab.workspace_id = first.into();
    }
    for pane in &mut snapshot.panes {
        pane.workspace_id = first.into();
    }
    snapshot
}

fn agent_in(workspace: &str, pane: &str, status: AgentStatus, seq: u64) -> ClientShellAgent {
    ClientShellAgent {
        pane_id: pane.into(),
        workspace_id: workspace.into(),
        tab_id: "tab_1".into(),
        name: Some(pane.into()),
        display_agent: None,
        agent: Some("pi".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: status,
        state_change_seq: seq,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: false,
    }
}

fn pins(snapshot: &mut ClientShellSnapshot, pins: &[(&str, u64)]) {
    let facts = snapshot.resource_facts.get_or_insert_with(Default::default);
    facts.workspace_pins = Some(pins.iter().map(|(id, pin)| ((*id).into(), *pin)).collect());
}

fn group(snapshot: &mut ClientShellSnapshot, parent: &str, children: &[&str]) {
    for workspace in &mut snapshot.workspaces {
        let linked = children.contains(&workspace.workspace_id.as_str());
        if linked || workspace.workspace_id == parent {
            workspace.worktree = Some(ClientShellWorktree {
                key: "repo".into(),
                label: "repo".into(),
                is_linked_worktree: linked,
            });
        }
    }
}

/// Local plus `Build`, both online, Local active.
fn two_machines(
    config: &Config,
    local: &[Spec],
    remote: &[Spec],
) -> (ClientShellState, ClientEndpointId) {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
    let profile = build();
    let remote_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&remote_id, ClientEndpointStatus::Online);
    state.set_snapshot(Box::new(machine_snapshot("boot-1", local)));
    state.set_pane_surface(surface());
    state.set_endpoint_snapshot(
        &remote_id,
        Box::new(machine_snapshot("remote-boot", remote)),
    );
    (state, remote_id)
}

/// The online rows as (machine label, workspace id), in drawn order.
fn drawn(state: &ClientShellState) -> Vec<(String, String)> {
    let rows = state.lists().reachable_spaces().into_iter();
    rows.map(|row| {
        (
            state.endpoints[row.machine.index].label.clone(),
            row.workspace().workspace_id.clone(),
        )
    })
    .collect()
}

fn ids(state: &ClientShellState) -> Vec<String> {
    drawn(state).into_iter().map(|(_, id)| id).collect()
}

fn frame_rows(state: &mut ClientShellState, width: u16, height: u16) -> Vec<String> {
    let frame = state.compose(width, height).expect("frame");
    frame
        .cells
        .chunks(usize::from(frame.width))
        .map(|row| row.iter().map(|cell| cell.symbol.as_str()).collect())
        .collect()
}

fn text(rows: &[String]) -> String {
    rows.join("\n")
}

/// The workspace a key reached: (machine, workspace id).
fn reached(outcome: &ClientShellInput) -> Option<(ClientEndpointId, String)> {
    outcome.actions.iter().find_map(|action| match action {
        ClientShellAction::ActivateEndpoint {
            endpoint_id,
            target: Some(ClientEndpointFocusTarget::Workspace(id)),
        } => Some((endpoint_id.clone(), id.clone())),
        ClientShellAction::Endpoint {
            endpoint_id,
            request,
            ..
        } => match &request.method {
            crate::api::schema::Method::WorkspaceFocus(target) => {
                Some((endpoint_id.clone(), target.workspace_id.clone()))
            }
            _ => None,
        },
        _ => None,
    })
}

fn press_switch(state: &mut ClientShellState, index: usize) -> ClientShellInput {
    let mut outcome = ClientShellInput::default();
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::SwitchWorkspace(index)),
        &mut outcome,
    );
    outcome
}

fn click(state: &mut ClientShellState, rect: Rect) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x.saturating_add(1),
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })])
}

const LOCAL_SPACES: [Spec; 2] = [
    ("A", "alpha", AgentStatus::Idle),
    ("B", "bravo", AgentStatus::Working),
];

// ---- V3, V4: the setting and per-host mode

#[test]
fn the_setting_switches_the_layout_on_reload_and_per_host_ignores_the_token() {
    let mut per_host = config(false, WorkspaceSortConfig::Priority, true);
    per_host.ui.sidebar.spaces.rows = vec![vec![
        SpaceSidebarToken::StateIcon,
        SpaceSidebarToken::Machine,
        SpaceSidebarToken::Workspace,
    ]];
    let (mut state, remote) = two_machines(
        &per_host,
        &LOCAL_SPACES,
        &[("C", "charlie", AgentStatus::Blocked)],
    );
    let rows = frame_rows(&mut state, 100, 30);
    let text = text(&rows);
    assert_eq!(state.hits.machines.len(), 2, "one machine row per machine");
    assert!(
        text.contains("Local (2)") && text.contains("Build (1)"),
        "{text}"
    );
    // The token has no value per host: no space row carries a machine label.
    assert!(!text.contains("Local · alpha") && !text.contains("Build · charlie"));
    assert!(text.contains("alpha") && text.contains("charlie"));

    // `reload config` applies the loaded config to the client through this call.
    let reloaded = config(true, WorkspaceSortConfig::Priority, true);
    state.config.apply_live_config(&reloaded, &[], &[]);
    let text = text_of(&mut state);
    assert!(
        state.hits.machines.is_empty(),
        "online machines have no row of their own: {text}"
    );
    assert!(text.contains("spaces (3)"), "{text}");
    assert!(state
        .hits
        .workspaces
        .iter()
        .any(|hit| hit.endpoint_id == remote));
}

fn text_of(state: &mut ClientShellState) -> String {
    text(&frame_rows(state, 100, 30))
}

// ---- V5 to V9: the order

#[test]
fn priority_ranks_spaces_across_machines() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (state, _) = two_machines(
        &cfg,
        &LOCAL_SPACES,
        &[("C", "charlie", AgentStatus::Blocked)],
    );
    assert_eq!(ids(&state), ["C", "B", "A"]);
}

#[test]
fn recency_breaks_a_tie_with_the_clients_counter_not_the_servers() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&cfg));
    let profile = build();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);

    // A's agent changed first, with a high server counter; C's changed later,
    // with a low one. Only the client's own counter orders the two machines.
    let mut local = machine_snapshot("boot-1", &[("A", "alpha", AgentStatus::Working)]);
    local.agents = vec![agent_in("A", "pa", AgentStatus::Working, 900)];
    state.set_snapshot(Box::new(local));
    let mut other = machine_snapshot("remote-boot", &[("C", "charlie", AgentStatus::Working)]);
    other.agents = vec![agent_in("C", "pc", AgentStatus::Working, 3)];
    state.set_endpoint_snapshot(&remote, Box::new(other));
    assert_eq!(ids(&state), ["C", "A"]);
}

#[test]
fn pins_come_first_by_machine_then_by_pin_order() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &[
            ("U", "unpinned", AgentStatus::Blocked),
            ("P3", "p3", AgentStatus::Idle),
            ("P2", "p2", AgentStatus::Idle),
        ],
        &[("P1", "p1", AgentStatus::Idle)],
    );
    let mut local = machine_snapshot(
        "boot-1",
        &[
            ("U", "unpinned", AgentStatus::Blocked),
            ("P3", "p3", AgentStatus::Idle),
            ("P2", "p2", AgentStatus::Idle),
        ],
    );
    pins(&mut local, &[("P2", 1), ("P3", 2)]);
    state.set_snapshot(Box::new(local));
    let mut other = machine_snapshot("remote-boot", &[("P1", "p1", AgentStatus::Idle)]);
    pins(&mut other, &[("P1", 1)]);
    state.set_endpoint_snapshot(&remote, Box::new(other));
    assert_eq!(ids(&state), ["P2", "P3", "P1", "U"]);
}

/// Fork issue 550. The zero space is on the second machine, whose pins come
/// after those of the first.
#[test]
fn the_zero_space_of_any_machine_leads_and_its_key_goes_there() {
    let mut cfg = config(true, WorkspaceSortConfig::Priority, true);
    cfg.ui.sidebar.spaces.zero = Some("mon".into());
    let here = [
        ("A", "alpha", AgentStatus::Idle),
        ("B", "bravo", AgentStatus::Idle),
    ];
    let there = [
        ("P", "papa", AgentStatus::Idle),
        ("M", "mon", AgentStatus::Idle),
    ];
    let (mut state, remote) = two_machines(&cfg, &here, &there);
    let mut local = machine_snapshot("boot-1", &here);
    pins(&mut local, &[("B", 1)]);
    state.set_snapshot(Box::new(local));
    let mut other = machine_snapshot("remote-boot", &there);
    assert!(
        reached(&state.handle_input_bytes(b"\x020")).is_none(),
        "an unpinned one has no number"
    );
    pins(&mut other, &[("P", 1), ("M", 2)]);
    state.set_endpoint_snapshot(&remote, Box::new(other));
    assert_eq!(ids(&state), ["M", "B", "P", "A"]);

    let to = |id: &str, endpoint: &ClientEndpointId| Some((endpoint.clone(), id.to_owned()));
    let local_id = ClientEndpointId::Local;
    assert_eq!(reached(&press_switch(&mut state, 0)), to("B", &local_id));
    assert_eq!(reached(&press_switch(&mut state, 2)), to("A", &local_id));
    assert_eq!(reached(&press_switch(&mut state, 3)), None);
    assert_eq!(
        reached(&state.handle_input_bytes(b"\x020")),
        to("M", &remote)
    );
}

/// Fork issue 605. The second machine needs the pin for its own number 0; in
/// this list its zero space is one without a pin.
#[test]
fn the_zero_space_of_another_machine_is_not_a_pin_here() {
    for sort in [WorkspaceSortConfig::Priority, WorkspaceSortConfig::Manual] {
        let mut cfg = config(true, sort, true);
        cfg.ui.sidebar.spaces.zero = Some("mon".into());
        let here = [
            ("A", "alpha", AgentStatus::Idle),
            ("M", "mon", AgentStatus::Idle),
        ];
        let there = [
            ("N", "mon", AgentStatus::Idle),
            ("P", "papa", AgentStatus::Idle),
        ];
        let (mut state, remote) = two_machines(&cfg, &here, &there);
        let mut local = machine_snapshot("boot-1", &here);
        pins(&mut local, &[("M", 1)]);
        state.set_snapshot(Box::new(local));
        let mut other = machine_snapshot("remote-boot", &there);
        pins(&mut other, &[("N", 1), ("P", 2)]);
        state.set_endpoint_snapshot(&remote, Box::new(other));

        assert_eq!(ids(&state), ["M", "P", "A", "N"], "{sort:?}");
        let marks = state
            .lists()
            .reachable_spaces()
            .into_iter()
            .map(|row| row.entry.pin_rank)
            .collect::<Vec<_>>();
        assert_eq!(marks, [Some(0), Some(0), None, None], "{sort:?}");
        assert_eq!(
            reached(&state.handle_input_bytes(b"\x020")),
            Some((ClientEndpointId::Local, "M".to_owned())),
        );
    }
}

#[test]
fn the_zero_key_and_the_navigate_digit_work_with_one_machine() {
    let mut cfg = Config::default();
    cfg.ui.sidebar.spaces.zero = Some("mon".into());
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&cfg));
    let mut local = machine_snapshot(
        "boot-1",
        &[
            ("A", "alpha", AgentStatus::Idle),
            ("M", "mon", AgentStatus::Idle),
        ],
    );
    pins(&mut local, &[("A", 1), ("M", 2)]);
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(surface());
    let mon = Some((ClientEndpointId::Local, "M".to_owned()));
    assert_eq!(reached(&state.handle_input_bytes(b"\x020")), mon);
    state.mode = ClientShellMode::Navigate;
    assert_eq!(reached(&state.handle_input_bytes(b"0")), mon);
    let first = Some((ClientEndpointId::Local, "A".to_owned()));
    assert_eq!(reached(&press_switch(&mut state, 0)), first);
}

#[test]
fn manual_sort_keeps_each_machines_own_order_machine_after_machine() {
    let cfg = config(true, WorkspaceSortConfig::Manual, true);
    let (state, _) = two_machines(
        &cfg,
        &[
            ("A", "alpha", AgentStatus::Idle),
            ("B", "bravo", AgentStatus::Idle),
        ],
        &[
            ("C", "charlie", AgentStatus::Idle),
            ("D", "delta", AgentStatus::Blocked),
        ],
    );
    assert_eq!(ids(&state), ["A", "B", "C", "D"]);
}

#[test]
fn a_worktree_group_stays_whole_in_the_merged_list() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &[("L", "local", AgentStatus::Idle)],
        &[("G", "repo", AgentStatus::Idle)],
    );
    let mut other = machine_snapshot(
        "remote-boot",
        &[
            ("G", "repo", AgentStatus::Idle),
            ("g1", "one", AgentStatus::Blocked),
            ("g2", "two", AgentStatus::Idle),
        ],
    );
    group(&mut other, "G", &["g1", "g2"]);
    state.set_endpoint_snapshot(&remote, Box::new(other));
    assert_eq!(ids(&state), ["G", "g1", "g2", "L"]);
}

// ---- V10, V11: numbers and keys

#[test]
fn drawn_numbers_and_every_key_reach_the_same_rows_during_a_bubble() {
    let cfg = config(true, WorkspaceSortConfig::Priority, false);
    let (mut state, remote) = two_machines(
        &cfg,
        &LOCAL_SPACES,
        &[
            ("C", "charlie", AgentStatus::Idle),
            ("D", "delta", AgentStatus::Idle),
        ],
    );
    state.sidebar_collapsed = true;
    let t0 = std::time::Instant::now();
    state.tick_sort_motion(t0);
    // D turns blocked on the other machine: it must travel up one unit per step.
    let mut next = machine_snapshot(
        "remote-boot",
        &[
            ("C", "charlie", AgentStatus::Idle),
            ("D", "delta", AgentStatus::Blocked),
        ],
    );
    next.revision += 1;
    state.set_endpoint_snapshot(&remote, Box::new(next));
    state.tick_sort_motion(t0);
    let settle = std::time::Duration::from_millis(cfg.ui.sort_motion_settle_ms);
    assert!(state.tick_sort_motion(t0 + settle), "the first step moves");
    let mid = ids(&state);
    assert_eq!(
        mid,
        ["B", "A", "D", "C"],
        "D moved one unit up, not to the top"
    );

    let rows = frame_rows(&mut state, 100, 30);
    let mut seen = Vec::new();
    for hit in &state.hits.workspaces {
        let row = &rows[usize::from(hit.rect.y)];
        let symbols = row.chars().collect::<Vec<_>>();
        let jump = symbols[usize::from(hit.rect.x) + 1];
        seen.push((jump, hit.endpoint_id.clone(), hit.workspace_id.clone()));
    }
    assert_eq!(seen.len(), 4);
    for (jump, endpoint_id, workspace_id) in &seen {
        let digit = jump
            .to_digit(10)
            .unwrap_or_else(|| panic!("jump {jump:?} in {seen:?}\n{}", rows.join("\n")))
            as usize
            - 1;
        let outcome = press_switch(&mut state, digit);
        assert_eq!(
            reached(&outcome),
            Some((endpoint_id.clone(), workspace_id.clone())),
            "digit {jump}"
        );
        // The navigate-mode digit takes the same row.
        state.mode = ClientShellMode::Navigate;
        let outcome = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(KeyCode::Char(*jump), KeyModifiers::empty()),
        )]);
        assert_eq!(
            reached(&outcome),
            Some((endpoint_id.clone(), workspace_id.clone())),
            "navigate digit {jump}"
        );
        state.mode = ClientShellMode::Terminal;
    }
    assert_eq!(
        seen.iter().map(|(_, _, id)| id.clone()).collect::<Vec<_>>(),
        mid
    );
}

#[test]
fn a_number_reaches_another_machine_and_next_wraps_in_drawn_order() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &[("A", "alpha", AgentStatus::Idle)],
        &[("C", "charlie", AgentStatus::Blocked)],
    );
    assert_eq!(ids(&state), ["C", "A"]);
    let outcome = press_switch(&mut state, 0);
    assert_eq!(reached(&outcome), Some((remote.clone(), "C".into())));
    assert!(
        press_switch(&mut state, 2).actions.is_empty(),
        "no third row"
    );

    // Local's A is focused and is the last row: next wraps to row 1, on Build.
    let mut outcome = ClientShellInput::default();
    assert!(
        state.handle_endpoint_navigation(crate::input::KeybindAction::NextWorkspace, &mut outcome)
    );
    assert_eq!(reached(&outcome), Some((remote.clone(), "C".into())));
    let mut outcome = ClientShellInput::default();
    assert!(state
        .handle_endpoint_navigation(crate::input::KeybindAction::PreviousWorkspace, &mut outcome));
    assert_eq!(reached(&outcome), Some((remote, "C".into())));
}

#[test]
fn navigate_up_and_down_walk_the_merged_rows() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &[("A", "alpha", AgentStatus::Idle)],
        &[("C", "charlie", AgentStatus::Blocked)],
    );
    state.mode = ClientShellMode::Navigate;
    state.move_navigate_workspace(1);
    let first = state.navigate_workspace_id.clone().expect("a selection");
    assert!(first.matches(&remote, "C"));
    state.move_navigate_workspace(1);
    assert!(state
        .navigate_workspace_id
        .as_ref()
        .is_some_and(|target| target.matches(&ClientEndpointId::Local, "A")));
}

// ---- V12 to V14: offline blocks, duplicates

#[test]
fn machines_that_are_not_online_sit_at_the_end_dim_and_unnumbered() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &LOCAL_SPACES,
        &[("C", "charlie", AgentStatus::Blocked)],
    );
    for status in [
        ClientEndpointStatus::Reconnecting,
        ClientEndpointStatus::Connecting,
        ClientEndpointStatus::Attention,
    ] {
        state.set_endpoint_status(&remote, status);
        assert_eq!(ids(&state), ["B", "A"], "{status:?}: online rows renumber");
        let rows = frame_rows(&mut state, 100, 30);
        let body = text(&rows);
        let status_row = rows
            .iter()
            .position(|row| row.contains("Build"))
            .unwrap_or_else(|| panic!("no status row for {status:?}:\n{body}"));
        let space_rows = ["alpha", "bravo", "charlie"].map(|label| {
            rows.iter()
                .position(|row| row.contains(label))
                .unwrap_or_else(|| panic!("no {label} row:\n{body}"))
        });
        assert!(
            space_rows[0] < status_row && space_rows[1] < status_row,
            "online rows come first:\n{body}"
        );
        assert!(status_row < space_rows[2], "the cached row sits under it");
        assert_eq!(
            state.hits.machines.len(),
            1,
            "only the offline machine has a row"
        );
        assert_eq!(state.hits.machines[0].endpoint_id, remote);
        let dim = ratatui::style::Modifier::DIM.bits();
        let frame = state.compose(100, 30).unwrap();
        let column = rows[space_rows[2]]
            .split("charlie")
            .next()
            .unwrap()
            .chars()
            .count();
        let offline_cell = &frame.cells[space_rows[2] * usize::from(frame.width) + column];
        assert_ne!(offline_cell.modifier & dim, 0, "{status:?}: the row is dim");
    }
    state.set_endpoint_status(&remote, ClientEndpointStatus::Attention);
    state.set_machine_diagnostic(&remote, "Permission denied (keyboard-interactive)".into());
    let body = text_of(&mut state);
    assert!(body.contains("! auth"), "{body}");
    assert!(
        press_switch(&mut state, 2).actions.is_empty(),
        "no number for it"
    );
    let mut offline = state
        .lists()
        .spaces()
        .filter(|list| list.machine.is_some())
        .flat_map(|list| list.rows())
        .peekable();
    assert!(offline.peek().is_some());
    assert!(offline.all(|row| row.entry.visible_index == WorkspaceEntry::UNNUMBERED));
}

#[test]
fn a_machine_without_a_snapshot_shows_only_its_status_row() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&cfg));
    let profile = lab();
    let lab_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_snapshot(Box::new(machine_snapshot("boot-1", &LOCAL_SPACES)));
    state.set_pane_surface(surface());
    let rows = frame_rows(&mut state, 100, 30);
    let body = text(&rows);
    assert_eq!(ids(&state), ["B", "A"]);
    assert_eq!(state.hits.machines.len(), 1, "{body}");
    assert_eq!(state.hits.machines[0].endpoint_id, lab_id);
    let lab_row = rows
        .iter()
        .position(|row| row.contains("Lab"))
        .expect("Lab row");
    let last_space = rows.iter().rposition(|row| row.contains("alpha")).unwrap();
    assert!(lab_row > last_space, "{body}");
}

#[test]
fn a_machine_that_comes_back_rejoins_the_merged_order() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &LOCAL_SPACES,
        &[("C", "charlie", AgentStatus::Blocked)],
    );
    assert_eq!(ids(&state), ["C", "B", "A"]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
    assert_eq!(ids(&state), ["B", "A"]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    assert_eq!(ids(&state), ["C", "B", "A"]);
}

#[test]
fn the_same_name_on_two_machines_is_two_rows_each_with_its_own_target() {
    let cfg = config(true, WorkspaceSortConfig::Manual, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &[("ws_1", "api", AgentStatus::Idle)],
        &[("ws_1", "api", AgentStatus::Idle)],
    );
    let body = text_of(&mut state);
    assert!(
        body.contains("Local · api") && body.contains("Build · api"),
        "{body}"
    );
    let hits = state
        .hits
        .workspaces
        .iter()
        .map(|hit| (hit.rect, hit.endpoint_id.clone()))
        .collect::<Vec<_>>();
    assert_eq!(hits.len(), 2);
    for (rect, endpoint_id) in hits {
        let outcome = click(&mut state, rect);
        let outcome = if outcome.actions.is_empty() {
            // A click lands on release.
            state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: rect.x.saturating_add(1),
                row: rect.y,
                modifiers: KeyModifiers::empty(),
            })])
        } else {
            outcome
        };
        assert_eq!(reached(&outcome), Some((endpoint_id, "ws_1".into())));
    }
    assert!(hits_endpoints(&state).contains(&remote));
}

fn hits_endpoints(state: &ClientShellState) -> Vec<ClientEndpointId> {
    state
        .hits
        .workspaces
        .iter()
        .map(|hit| hit.endpoint_id.clone())
        .collect()
}

// ---- V15: no move across machines

#[test]
fn dragging_a_space_over_another_machines_row_sends_nothing() {
    let cfg = config(true, WorkspaceSortConfig::Manual, true);
    let (mut state, remote) =
        two_machines(&cfg, &LOCAL_SPACES, &[("C", "charlie", AgentStatus::Idle)]);
    state.compose(100, 30).unwrap();
    let local = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id.is_local())
        .unwrap()
        .rect;
    let foreign = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == remote)
        .unwrap()
        .rect;
    let mouse = |kind, rect: Rect| {
        RawInputEvent::Mouse(MouseEvent {
            kind,
            column: rect.x.saturating_add(1),
            row: rect.y,
            modifiers: KeyModifiers::empty(),
        })
    };
    let mut actions = Vec::new();
    for event in [
        mouse(MouseEventKind::Down(MouseButton::Left), local),
        mouse(MouseEventKind::Drag(MouseButton::Left), foreign),
    ] {
        actions.extend(state.handle_raw_events(vec![event]).actions);
        assert!(
            state.chrome_drag.is_none(),
            "no drop indicator over the other machine"
        );
    }
    actions.extend(
        state
            .handle_raw_events(vec![mouse(MouseEventKind::Up(MouseButton::Left), foreign)])
            .actions,
    );
    assert!(
        !actions.iter().any(|action| matches!(
            action,
            ClientShellAction::Endpoint { request, .. }
                if matches!(
                    request.method,
                    crate::api::schema::Method::WorkspaceMove(_)
                        | crate::api::schema::Method::WorkspaceMoveBlock(_)
                )
        )),
        "{}",
        actions.len()
    );
}

// ---- V16: collapsed and mobile

#[test]
fn the_collapsed_sidebar_leads_each_row_with_the_machine_initial() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (mut state, _) = two_machines(
        &cfg,
        &LOCAL_SPACES,
        &[("C", "charlie", AgentStatus::Blocked)],
    );
    state.sidebar_collapsed = true;
    let rows = frame_rows(&mut state, 100, 30);
    assert_eq!(state.hits.workspaces.len(), 3);
    let cells = state
        .hits
        .workspaces
        .iter()
        .map(|hit| {
            let row = rows[usize::from(hit.rect.y)].chars().collect::<Vec<_>>();
            row[usize::from(hit.rect.x)..usize::from(hit.rect.x) + 3]
                .iter()
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    let icon = |status| state.config.state_icon(status).to_owned();
    assert_eq!(
        cells,
        [
            format!("B1{}", icon(AgentStatus::Blocked)),
            format!("L2{}", icon(AgentStatus::Working)),
            format!("L3{}", icon(AgentStatus::Idle)),
        ]
    );
}

#[test]
fn the_mobile_switcher_lists_spaces_in_the_merged_order() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &LOCAL_SPACES,
        &[("C", "charlie", AgentStatus::Blocked)],
    );
    state.mode = ClientShellMode::Navigate;
    let mobile_rows = frame_rows(&mut state, 44, 40).join("\n");
    let mut targets = state.hits.mobile_targets.clone();
    targets.sort_by_key(|(rect, _)| rect.y);
    let workspaces = targets
        .iter()
        .filter_map(|(_, target)| match target {
            ClientMobileTarget::Workspace {
                endpoint_id,
                workspace_id,
            } => Some((endpoint_id.clone(), workspace_id.clone())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!workspaces.is_empty(), "{mobile_rows}");
    assert_eq!(
        workspaces,
        [
            (remote, "C".to_owned()),
            (ClientEndpointId::Local, "B".to_owned()),
            (ClientEndpointId::Local, "A".to_owned()),
        ]
    );
}

// ---- fork issue 536: only rows under a machine header are nested

/// `P` pinned, a worktree group `G` with one child, and a plain space.
fn pinned_and_grouped(boot: &str) -> ClientShellSnapshot {
    let mut snapshot = machine_snapshot(
        boot,
        &[
            ("P", "pinned", AgentStatus::Idle),
            ("G", "grouped", AgentStatus::Working),
            ("g1", "child", AgentStatus::Idle),
        ],
    );
    // A linked worktree without a custom label shows its branch instead.
    for workspace in &mut snapshot.workspaces {
        workspace.custom_label = true;
    }
    pins(&mut snapshot, &[("P", 1)]);
    group(&mut snapshot, "G", &["g1"]);
    snapshot
}

fn spaces_rows(config: &mut Config, border: crate::config::SidebarActiveBorderConfig) {
    config.ui.sidebar_active_border = border;
    config.ui.sidebar.spaces.rows = vec![vec![
        SpaceSidebarToken::StateIcon,
        SpaceSidebarToken::Workspace,
    ]];
}

#[test]
fn merged_rows_start_where_the_plain_list_starts() {
    use super::space_appearance::compose;
    use crate::config::SidebarActiveBorderConfig;
    for border in [
        SidebarActiveBorderConfig::Off,
        SidebarActiveBorderConfig::Left,
    ] {
        let mut cfg = config(true, WorkspaceSortConfig::Manual, true);
        spaces_rows(&mut cfg, border);
        let mut plain = ClientShellState::new(ClientShellConfig::from_config(&cfg));
        plain.set_snapshot(Box::new(pinned_and_grouped("boot-1")));
        plain.set_pane_surface(surface());
        let plain_frame = compose(&mut plain);

        let (mut state, remote) =
            two_machines(&cfg, &LOCAL_SPACES, &[("C", "charlie", AgentStatus::Idle)]);
        state.set_snapshot(Box::new(pinned_and_grouped("boot-1")));
        let frame = compose(&mut state);

        // From the row's first cell to the end of the name, both lists draw
        // the same cells: active bar, pin marker, worktree toggle, state
        // icon and name.
        for name in ["pinned", "grouped", "child"] {
            let (plain_x, plain_y) = plain_frame.find(name);
            let (x, y) = frame.find(name);
            assert_eq!(x, plain_x, "{border:?}: {name} starts in the same column");
            for column in 0..x + name.len() as u16 {
                assert_eq!(
                    frame.cell(column, y).symbol,
                    plain_frame.cell(column, plain_y).symbol,
                    "{border:?}: {name}, column {column}"
                );
            }
        }
        let (charlie_x, _) = frame.find("charlie");
        assert_eq!(
            charlie_x,
            frame.find("pinned").0,
            "{border:?}: the other machine's rows line up too"
        );

        // The pin marker's click cell is the cell that shows it.
        let plain_marker = plain.hits.pin_markers[0].0;
        let marker = state.hits.pin_markers[0].0;
        assert_eq!(marker.x, plain_marker.x, "{border:?}");
        assert_eq!(frame.cell(marker.x, marker.y).symbol, "↑", "{border:?}");
        let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: marker.x,
            row: marker.y,
            modifiers: KeyModifiers::empty(),
        })]);
        assert!(
            outcome.actions.iter().any(|action| matches!(
                action,
                ClientShellAction::Endpoint { request, .. }
                    if matches!(
                        &request.method,
                        crate::api::schema::Method::WorkspaceUnpin(target)
                            if target.workspace_id == "P"
                    )
            )),
            "{border:?}: a click on the marker unpins"
        );

        // A machine that is not online keeps its header, with its rows
        // nested 2 cells under it.
        state.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
        let frame = compose(&mut state);
        assert_eq!(state.hits.machines.len(), 1);
        assert_eq!(
            frame.find("charlie").0,
            frame.find("pinned").0 + 2,
            "{border:?}: the offline row is nested"
        );
        assert_eq!(frame.find("pinned").0, plain_frame.find("pinned").0);

        // Per machine, every row sits under a header.
        cfg.ui.spaces_grouping = SpacesGroupingConfig::PerHost;
        state.config.apply_live_config(&cfg, &[], &[]);
        let frame = compose(&mut state);
        for name in ["pinned", "grouped", "child"] {
            assert_eq!(
                frame.find(name).0,
                plain_frame.find(name).0 + 2,
                "{border:?}: {name} is nested per machine"
            );
        }
    }
}

#[test]
fn an_offline_row_stays_nested_when_its_header_is_scrolled_away() {
    use super::space_appearance::compose;
    let mut cfg = config(true, WorkspaceSortConfig::Manual, true);
    spaces_rows(&mut cfg, crate::config::SidebarActiveBorderConfig::Off);
    let ids: Vec<&'static str> = (0..30)
        .map(|index| &*Box::leak(format!("off{index:02}").into_boxed_str()))
        .collect();
    let offline: Vec<Spec> = ids.iter().map(|id| (*id, *id, AgentStatus::Idle)).collect();
    let (mut state, remote) = two_machines(&cfg, &LOCAL_SPACES, &offline);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
    // Otherwise each frame scrolls back to the focused space.
    state.config.follow_workspace = false;
    let online_x = compose(&mut state).find("alpha").0;

    state.workspace_scroll = state.hits.workspace_max_scroll;
    let frame = compose(&mut state);
    assert!(state.workspace_scroll > 0, "the list scrolls");
    assert!(state.hits.machines.is_empty(), "the header is out of view");
    assert_eq!(frame.find("off29").0, online_x + 2);
}

// ---- unchanged paths

#[test]
fn a_new_space_is_still_created_on_the_active_machine() {
    let cfg = config(true, WorkspaceSortConfig::Priority, true);
    let (mut state, _) = two_machines(
        &cfg,
        &LOCAL_SPACES,
        &[("C", "charlie", AgentStatus::Blocked)],
    );
    let body = text_of(&mut state);
    assert!(body.contains("new · Local"), "{body}");
}

// ---- fork issue 528: each machine's own space appearance

#[test]
fn merged_list_shows_each_machines_own_appearance() {
    use super::space_appearance::{appearance, compose};
    let cfg = config(true, WorkspaceSortConfig::Manual, true);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&cfg));
    let profile = build();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    // The same workspace id on both machines, each with its own colour.
    let mut local = machine_snapshot("boot-1", &[("ws_1", "alpha", AgentStatus::Idle)]);
    appearance(&mut local, &[("ws_1", Some("\u{f489}"), Some("mauve"))]);
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(surface());
    let mut other = machine_snapshot("remote-boot", &[("ws_1", "romeo", AgentStatus::Idle)]);
    appearance(&mut other, &[("ws_1", Some("\u{f489}"), Some("red"))]);
    state.set_endpoint_snapshot(&remote, Box::new(other));

    let frame = compose(&mut state);
    let (lx, ly) = frame.find("alpha");
    let (rx, ry) = frame.find("romeo");
    assert_eq!(lx, rx, "the names align across machines");
    assert_eq!(
        frame.cell(lx - 3, ly).fg,
        crate::protocol::color_to_u32(ratatui::style::Color::Rgb(0xcb, 0xa6, 0xf7))
    );
    assert_eq!(
        frame.cell(rx - 3, ry).fg,
        crate::protocol::color_to_u32(ratatui::style::Color::Rgb(0xf3, 0x8b, 0xa8))
    );
}

#[test]
fn a_separator_behind_the_machine_name_has_one_space_on_each_side() {
    use super::space_appearance::{appearance, compose};
    let cfg = config(true, WorkspaceSortConfig::Manual, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &[("A", "alpha", AgentStatus::Idle)],
        &[("C", "charlie", AgentStatus::Idle)],
    );
    for (icon, before_name) in [
        (Some("▸"), "uild ▸ "),
        (Some("▪"), "uild ▪ "),
        (Some("·"), "uild · "),
        (Some("\u{f489}"), "ild \u{f489}  "),
    ] {
        let mut other = machine_snapshot("remote-boot", &[("C", "charlie", AgentStatus::Idle)]);
        appearance(&mut other, &[("C", icon, Some("mauve"))]);
        state.set_endpoint_snapshot(&remote, Box::new(other));
        let frame = compose(&mut state);
        let (x, y) = frame.find("charlie");
        let drawn: String = (x - 7..x)
            .map(|x| frame.cell(x, y).symbol.as_str())
            .collect();
        assert_eq!(drawn, before_name);
        let icon_x = x - if icon == Some("\u{f489}") { 3 } else { 2 };
        assert_eq!(
            frame.cell(icon_x, y).fg,
            crate::protocol::color_to_u32(ratatui::style::Color::Rgb(0xcb, 0xa6, 0xf7))
        );
    }
}

#[test]
fn an_older_server_shows_no_icon_and_no_menu_entry() {
    use super::space_appearance::{appearance, compose};
    let cfg = config(true, WorkspaceSortConfig::Manual, true);
    let (mut state, remote) = two_machines(
        &cfg,
        &[("A", "alpha", AgentStatus::Idle)],
        &[("C", "charlie", AgentStatus::Idle)],
    );
    let mut local = machine_snapshot("boot-1", &[("A", "alpha", AgentStatus::Idle)]);
    appearance(&mut local, &[("A", Some("\u{f489}"), Some("mauve"))]);
    state.set_snapshot(Box::new(local));

    let frame = compose(&mut state);
    let (lx, _) = frame.find("alpha");
    let (rx, ry) = frame.find("charlie");
    assert_eq!(lx, rx + 1, "the older server's row has no icon slot");
    let drawn: String = (rx - 7..rx)
        .map(|x| frame.cell(x, ry).symbol.as_str())
        .collect();
    assert_eq!(drawn, "uild · ", "the dot stands between machine and name");

    // Right-click each row through the real hit test. Local advertises the
    // method and offers the entry after Rename. The older server's row
    // offers no entry: the client opens a space menu only for the active
    // machine, so a right-click on an inactive machine's row opens none.
    state.set_endpoint_methods(Some(vec!["workspace.set_appearance".into()]));
    state.set_endpoint_methods_for(&remote, Some(vec!["workspace.pin".into()]));
    let right_click = |state: &mut ClientShellState, name: &str| -> Option<Vec<String>> {
        let frame = compose(state);
        let (x, y) = frame.find(name);
        assert!(
            state
                .hits
                .workspaces
                .iter()
                .any(|hit| super::super::contains(hit.rect, (x, y))),
            "{name} is a space row"
        );
        state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: x,
            row: y,
            modifiers: KeyModifiers::empty(),
        })]);
        match state.overlay.take() {
            Some(ClientShellOverlay::ContextMenu(menu)) => Some(
                menu.items()
                    .iter()
                    .map(|item| item.label.to_string())
                    .collect(),
            ),
            _ => None,
        }
    };
    let local_menu = right_click(&mut state, "alpha").expect("Local's space menu");
    let rename = local_menu
        .iter()
        .position(|label| label == "Rename")
        .expect("Rename");
    assert_eq!(local_menu[rename + 1], "Icon & colour...", "{local_menu:?}");
    let older_menu = right_click(&mut state, "charlie");
    assert!(
        !older_menu
            .iter()
            .flatten()
            .any(|label| label == "Icon & colour..."),
        "{older_menu:?}"
    );
}

#[test]
fn agent_names_align_across_machines_when_one_has_an_appearance() {
    use super::space_appearance::{appearance, compose};
    let mut cfg = config(true, WorkspaceSortConfig::Manual, true);
    cfg.ui.sidebar.agents.rows = vec![vec![
        crate::config::AgentSidebarToken::StateIcon,
        crate::config::AgentSidebarToken::SpaceIcon,
        crate::config::AgentSidebarToken::Agent,
    ]];
    let (mut state, remote) = two_machines(
        &cfg,
        &[("A", "alpha", AgentStatus::Idle)],
        &[("C", "charlie", AgentStatus::Idle)],
    );
    let mut local = machine_snapshot("boot-1", &[("A", "alpha", AgentStatus::Idle)]);
    local.agents = vec![agent_in("A", "agent-local", AgentStatus::Idle, 1)];
    appearance(&mut local, &[("A", Some("\u{f489}"), Some("mauve"))]);
    state.set_snapshot(Box::new(local));
    let mut other = machine_snapshot("remote-boot", &[("C", "charlie", AgentStatus::Idle)]);
    other.agents = vec![agent_in("C", "agent-remote", AgentStatus::Idle, 2)];
    state.set_endpoint_snapshot(&remote, Box::new(other));

    let frame = compose(&mut state);
    let (lx, ly) = frame.find("agent-local");
    let (rx, ry) = frame.find("agent-remote");
    assert_eq!(lx, rx, "the agent names start in one column");
    assert_eq!(frame.cell(lx - 3, ly).symbol, "\u{f489}");
    assert_eq!(frame.cell(rx - 3, ry).symbol, "·", "a dim dot");
    assert_eq!(
        frame.cell(rx - 3, ry).fg,
        crate::protocol::color_to_u32(state.config.palette.overlay0)
    );
    assert_eq!(frame.cell(rx - 2, ry).symbol, " ");
}
