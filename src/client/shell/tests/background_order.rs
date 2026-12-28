//! Where an agent held Working only by its own background work sorts when the
//! order line names `background` (fork issue 535).

use super::*;
use crate::client::endpoint::{
    ClientEndpointId, ClientEndpointStatus, ProfileId, SavedSshEndpoint,
};
use crate::client::shell::agent_sidebar::{agent_edge_item, agent_rows};
use crate::config::{
    AgentPanelSortConfig, SortMotionConfig, SpacesGroupingConfig, WorkspaceSortConfig,
};

const NAMED: &str = "blocked, working, background, done, idle";
const LEFT_OUT: &str = "blocked, working, done, idle";

fn config(line: &str) -> Config {
    let mut config = Config::default();
    config.ui.agent_panel_sort = AgentPanelSortConfig::Priority;
    config.ui.agent_panel_order = Some(line.into());
    config.ui.workspace_sort = WorkspaceSortConfig::Priority;
    config.ui.workspace_order = Some(line.into());
    config.ui.spaces_grouping = SpacesGroupingConfig::Merged;
    config.ui.sort_motion = SortMotionConfig::Instant;
    config
}

/// One space per agent, each named after its agent: (name, status, change counter).
/// `held` is the agent the server reports as held by background work.
pub(super) fn machine(
    boot: &str,
    agents: &[(&str, AgentStatus, u64)],
    held: &str,
) -> ClientShellSnapshot {
    let mut snapshot = snapshot();
    snapshot.boot_id = boot.into();
    let template = snapshot.workspaces[0].clone();
    snapshot.workspaces = agents
        .iter()
        .enumerate()
        .map(|(index, (name, status, _))| ClientShellWorkspace {
            workspace_id: format!("space_{name}"),
            label: (*name).into(),
            number: index + 1,
            focused: index == 0,
            agent_status: *status,
            ..template.clone()
        })
        .collect();
    snapshot.focused_workspace_id = Some(snapshot.workspaces[0].workspace_id.clone());
    snapshot.agents = agents
        .iter()
        .map(|(name, status, seq)| ClientShellAgent {
            pane_id: (*name).into(),
            workspace_id: format!("space_{name}"),
            tab_id: "tab_1".into(),
            name: Some((*name).into()),
            display_agent: None,
            agent: Some("pi".into()),
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            agent_status: *status,
            state_change_seq: *seq,
            state_labels: Vec::new(),
            tokens: Vec::new(),
            focused: false,
        })
        .collect();
    snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
        workspace_sort: Some("priority".into()),
        background_activity: Some([(held.to_owned(), true)].into_iter().collect()),
        ..Default::default()
    });
    snapshot
}

/// `held` changed last, `turn` is in a foreground turn, `done` finished.
fn one_machine() -> ClientShellSnapshot {
    machine(
        "boot-1",
        &[
            ("done", AgentStatus::Done, 5),
            ("held", AgentStatus::Working, 9),
            ("turn", AgentStatus::Working, 1),
        ],
        "held",
    )
}

fn agents_of_one_machine(line: &str) -> Vec<String> {
    let config = ClientShellConfig::from_config(&config(line));
    agent_rows(&one_machine(), &config, config.agent_sort())
        .rows
        .into_iter()
        .map(|row| row.pane_id)
        .collect()
}

fn spaces_of_one_machine(line: &str) -> Vec<String> {
    let snapshot = one_machine();
    let order = crate::config::StatusOrder::parse("workspace_order", line).0;
    super::super::sidebar::workspace_entries_in(&snapshot, &HashSet::new(), None, order)
        .iter()
        .map(|entry| snapshot.workspaces[entry.index].label.clone())
        .collect()
}

/// `turn` and `done` run on this machine; `held` runs on another one, which
/// this client heard from last.
pub(super) fn two_machines(line: &str) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config(line)));
    let profile = SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "dev@build.example".into(),
        session: "agents".into(),
        enabled: true,
    };
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    state.set_snapshot(Box::new(machine(
        "boot-1",
        &[
            ("done", AgentStatus::Done, 5),
            ("turn", AgentStatus::Working, 1),
        ],
        "",
    )));
    state.set_endpoint_snapshot(
        &remote,
        Box::new(machine(
            "remote-boot",
            &[("held", AgentStatus::Working, 1)],
            "held",
        )),
    );
    state
}

fn agents_across_machines(line: &str) -> Vec<String> {
    let state = two_machines(line);
    aggregate_navigation::aggregate_agent_rows(
        &state.endpoints,
        &state.active_endpoint_id,
        state.config.agent_sort(),
        None,
    )
    .into_iter()
    .map(|row| row.agent.pane_id.clone())
    .collect()
}

fn spaces_across_machines(line: &str) -> Vec<String> {
    two_machines(line)
        .merged_spaces(false)
        .rows
        .iter()
        .map(|row| row.workspace().label.clone())
        .collect()
}

/// The names one list draws under an order line, first row first.
type List = fn(&str) -> Vec<String>;

#[test]
fn background_held_agents_sort_below_foreground_work() {
    let lists: [(&str, List); 4] = [
        ("agents of one machine", agents_of_one_machine),
        ("agents across machines", agents_across_machines),
        ("spaces of one machine", spaces_of_one_machine),
        ("spaces across machines", spaces_across_machines),
    ];
    for (name, list) in lists {
        assert_eq!(list(NAMED), ["turn", "held", "done"], "{name}");
        // Without the token both share the `working` slot, the latest change first.
        assert_eq!(list(LEFT_OUT), ["held", "turn", "done"], "{name}");
    }
}

#[test]
fn an_edge_row_uses_the_slot_the_list_sorts_by() {
    let config = ClientShellConfig::from_config(&config(NAMED));
    let slots = agent_rows(&one_machine(), &config, config.agent_sort())
        .rows
        .iter()
        .map(|row| (row.pane_id.clone(), agent_edge_item(row, &config).slot))
        .collect::<Vec<_>>();
    assert_eq!(
        slots,
        [
            ("turn".to_owned(), Some(1)),
            ("held".to_owned(), Some(2)),
            ("done".to_owned(), Some(3)),
        ]
    );
}
