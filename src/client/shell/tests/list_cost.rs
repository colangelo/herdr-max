//! What the two lists cost, with 60 agents and 40 spaces over three machines.

use std::time::{Duration, Instant};

use super::background_order::machine;
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::config::{AgentPanelSortConfig, SpacesGroupingConfig, WorkspaceSortConfig};

fn window(grouping: SpacesGroupingConfig) -> ClientShellState {
    let mut config = Config::default();
    config.ui.spaces_grouping = grouping;
    config.ui.agent_panel_sort = AgentPanelSortConfig::Priority;
    config.ui.workspace_sort = WorkspaceSortConfig::Priority;
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profiles = ["a", "b"].map(|id| SavedSshEndpoint {
        id: ProfileId::parse(id.repeat(32)).expect("id"),
        label: format!("Machine {id}"),
        target: format!("dev@{id}.example"),
        session: "agents".into(),
        enabled: true,
    });
    state.set_endpoint_catalog(&profiles);
    let ids = state.endpoints.iter().map(|e| e.endpoint_id.clone());
    let states = [
        AgentStatus::Idle,
        AgentStatus::Working,
        AgentStatus::Idle,
        AgentStatus::Blocked,
        AgentStatus::Done,
    ];
    for (index, id) in ids.collect::<Vec<_>>().iter().enumerate() {
        let spaces = [14, 13, 13][index];
        let names = (0..20).map(|at| format!("agent-{index}-{at}"));
        let names = names.collect::<Vec<_>>();
        let agents = names.iter().enumerate();
        let agents = agents.map(|(at, name)| (name.as_str(), states[at % 5], at as u64 * 7 % 20));
        let mut snapshot = machine(&format!("boot-{index}"), &agents.collect::<Vec<_>>(), "");
        snapshot.workspaces.truncate(spaces);
        for (at, agent) in snapshot.agents.iter_mut().enumerate() {
            agent.workspace_id = snapshot.workspaces[at % spaces].workspace_id.clone();
        }
        state.set_endpoint_status(id, ClientEndpointStatus::Online);
        state.set_endpoint_snapshot(id, Box::new(snapshot));
    }
    state.set_pane_surface(surface());
    state
}

/// Run with `cargo test --release list_cost_profile -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn list_cost_profile() {
    const ROUNDS: u32 = 2_000;
    for grouping in [SpacesGroupingConfig::PerHost, SpacesGroupingConfig::Merged] {
        let mut state = window(grouping);
        let mut best = [Duration::MAX; 3];
        for _ in 0..7 {
            let mut now = Instant::now();
            let start = Instant::now();
            for _ in 0..ROUNDS {
                now += Duration::from_millis(100);
                std::hint::black_box(state.tick_sort_motion(now));
            }
            best[0] = best[0].min(start.elapsed() / ROUNDS);
            let start = Instant::now();
            for _ in 0..ROUNDS {
                std::hint::black_box(state.compose(140, 60));
            }
            best[1] = best[1].min(start.elapsed() / ROUNDS);
            let key = crate::input::KeybindAction::NextAgent;
            let start = Instant::now();
            for _ in 0..ROUNDS {
                state.handle_endpoint_navigation(key, &mut ClientShellInput::default());
            }
            best[2] = best[2].min(start.elapsed() / ROUNDS);
        }
        println!(
            "LISTS {grouping:?}: tick {:?}, frame {:?}, key {:?}",
            best[0], best[1], best[2]
        );
    }
}
