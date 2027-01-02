//! What the two lists cost: one agent on one machine, or 15 or 60 agents over three
//! machines, without superspaces, with `all`, and with one of six chosen.

use std::time::{Duration, Instant};

use super::background_order::machine;
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::config::{AgentPanelSortConfig, SpacesGroupingConfig, WorkspaceSortConfig};

pub(super) fn window(
    grouping: SpacesGroupingConfig,
    agents: usize,
    superspaces: bool,
) -> ClientShellState {
    let tables = (0..6).map(|at| {
        format!("[[superspaces]]\nname = \"{at}\"\nfolder = [\"~/a/{at}\", \"~/b/{at}\"]\n")
    });
    let mut config: Config = toml::from_str(&tables.collect::<String>()).expect("config");
    config.ui.superspaces = superspaces;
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
    let several = agents > 1;
    state.set_endpoint_catalog(if several { &profiles } else { &[] });
    let ids = state.endpoints.iter().map(|e| e.endpoint_id.clone());
    let states = [
        AgentStatus::Idle,
        AgentStatus::Working,
        AgentStatus::Idle,
        AgentStatus::Blocked,
        AgentStatus::Done,
    ];
    for (index, id) in ids.collect::<Vec<_>>().iter().enumerate() {
        let agents = if several { agents / 3 } else { 1 };
        // 40 spaces for 60 agents.
        let spaces = (agents * [14, 13, 13][index] / 20).max(1);
        let names = (0..agents).map(|at| format!("agent-{index}-{at}"));
        let names = names.collect::<Vec<_>>();
        let agents = names.iter().enumerate();
        let agents = agents.map(|(at, name)| (name.as_str(), states[at % 5], at as u64 * 7 % 20));
        let mut snapshot = machine(&format!("boot-{index}"), &agents.collect::<Vec<_>>(), "");
        snapshot.workspaces.truncate(spaces);
        let pane = snapshot.panes[0].clone();
        let panes = names.iter().enumerate().map(|(at, name)| {
            let mut pane = pane.clone();
            pane.pane_id = name.clone();
            pane.cwd = Some(format!("/home/dev/a/{}/pages", at % 8));
            pane
        });
        snapshot.panes = panes.collect();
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
        for agents in [1, 15, 60] {
            for superspaces in [None, Some(None), Some(Some(1))] {
                let mut state = window(grouping, agents, superspaces.is_some());
                if let Some(chosen) = superspaces {
                    state.choose_superspace(chosen, &mut ClientShellInput::default());
                }
                let mut best = [Duration::MAX; 4];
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
                    let start = Instant::now();
                    for _ in 0..ROUNDS {
                        state.refresh_superspaces();
                    }
                    best[3] = best[3].min(start.elapsed() / ROUNDS);
                }
                let [tick, frame, key, members] = best;
                println!(
                    "LISTS {grouping:?}, {agents} agents, superspaces {superspaces:?}: \
                     tick {tick:?}, frame {frame:?}, key {key:?}, members {members:?}"
                );
            }
        }
    }
}
