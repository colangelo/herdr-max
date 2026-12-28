use super::*;
use ratatui::style::Color;

pub(super) fn pane_pin(snapshot: &ClientShellSnapshot, pane_id: &str) -> Option<u64> {
    snapshot
        .resource_facts
        .as_ref()?
        .pane_pins
        .as_ref()?
        .get(pane_id)
        .copied()
}

pub(super) fn workspace_pin(snapshot: &ClientShellSnapshot, workspace_id: &str) -> Option<u64> {
    snapshot
        .resource_facts
        .as_ref()?
        .workspace_pins
        .as_ref()?
        .get(workspace_id)
        .copied()
}

pub(super) fn marker_color(rank: usize) -> Color {
    const RAMP: [(u8, u8, u8); 4] = [
        (0xf4, 0x7b, 0x7b),
        (0xf4, 0xab, 0x7b),
        (0xf4, 0xdc, 0x7b),
        (0xdc, 0xf4, 0x7b),
    ];
    if let Some(&(r, g, b)) = RAMP.get(rank) {
        return Color::Rgb(r, g, b);
    }
    let k = rank - 4;
    let steps = if k == 0 { 0 } else { k.saturating_mul(2) + 1 };
    let channel = |top: u8, floor: u8| {
        let mut v = u32::from(top);
        for _ in 0..steps.min(64) {
            v = v * 90 / 100;
        }
        u8::try_from(v.max(u32::from(floor))).unwrap_or(floor)
    };
    Color::Rgb(
        channel(0xb5, 0x4f),
        channel(0xf0, 0x8a),
        channel(0xb0, 0x4a),
    )
}

pub(super) fn marker_rect(rect: Rect, lead: u16, config: &ClientShellConfig) -> Option<Rect> {
    let offset =
        u16::from(config.sidebar_active_border == crate::config::SidebarActiveBorderConfig::Left)
            + lead
            - 1;
    (rect.height > 0 && rect.width > offset).then(|| Rect::new(rect.x + offset, rect.y, 1, 1))
}
pub(super) fn workspace_marker(
    rect: Rect,
    entry: &WorkspaceEntry,
    config: &ClientShellConfig,
) -> Option<Rect> {
    entry.pin_rank?;
    marker_rect(
        rect,
        if entry.indented {
            3
        } else if entry.group_collapsed.is_some() {
            2
        } else {
            1
        },
        config,
    )
}

impl ClientShellState {
    pub(super) fn unpin_marker_at(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some((_, endpoint_id, method)) = self
            .hits
            .pin_markers
            .iter()
            .find(|(rect, _, _)| super::contains(*rect, point))
            .cloned()
        else {
            return false;
        };
        if endpoint_id == self.active_endpoint_id {
            self.push_endpoint_method(method, outcome);
        } else if let Some(endpoint) = self.endpoints.iter().find(|endpoint| {
            endpoint.endpoint_id == endpoint_id && endpoint.status == ClientEndpointStatus::Online
        }) {
            let method_name = crate::api::api_method_name(&method).to_owned();
            if endpoint
                .methods
                .as_ref()
                .is_some_and(|methods| !methods.contains(&method_name))
            {
                return true;
            }
            let Some(snapshot) = endpoint.snapshot.as_ref() else {
                return true;
            };
            let boot_id = snapshot.boot_id.clone();
            let id = format!("client-shell:{}", self.next_request_id);
            self.next_request_id = self.next_request_id.saturating_add(1);
            self.pending_requests.insert(
                id.clone(),
                PendingEndpointRequest {
                    boot_id: boot_id.clone(),
                    method_name,
                    confirmation_workspace_id: None,
                    force_target: None,
                    kind: PendingEndpointKind::Generic,
                },
            );
            outcome.actions.push(ClientShellAction::Endpoint {
                endpoint_id,
                boot_id,
                request: Box::new(crate::api::schema::Request { id, method }),
                view: None,
            });
        }
        true
    }

    pub(super) fn toggle_workspace_pin(
        &mut self,
        workspace_id: String,
        outcome: &mut ClientShellInput,
    ) {
        let Some(pins) = self
            .snapshot
            .as_deref()
            .and_then(|s| s.resource_facts.as_ref())
            .and_then(|f| f.workspace_pins.as_ref())
        else {
            return;
        };
        let target = crate::api::schema::WorkspaceTarget {
            workspace_id: workspace_id.clone(),
        };
        let method = if pins.contains_key(&workspace_id) {
            crate::api::schema::Method::WorkspaceUnpin(target)
        } else {
            crate::api::schema::Method::WorkspacePin(target)
        };
        self.push_endpoint_method(method, outcome);
    }
    pub(super) fn toggle_agent_pin(&mut self, pane_id: String, outcome: &mut ClientShellInput) {
        let Some(pins) = self
            .snapshot
            .as_deref()
            .and_then(|s| s.resource_facts.as_ref())
            .and_then(|f| f.pane_pins.as_ref())
        else {
            return;
        };
        let target = crate::api::schema::AgentTarget {
            target: pane_id.clone(),
        };
        let method = if pins.contains_key(&pane_id) {
            crate::api::schema::Method::AgentUnpin(target)
        } else {
            crate::api::schema::Method::AgentPin(target)
        };
        self.push_endpoint_method(method, outcome);
    }
}

#[cfg(test)]
mod tests {
    use super::super::list_order::machine_spaces;
    use super::*;

    fn default_config() -> ClientShellConfig {
        ClientShellConfig::from_config(&Config::default())
    }

    #[test]
    fn clicking_pin_marker_unpins_without_changing_focus_and_neighbor_does_nothing() {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(super::super::tests::snapshot()));
        let focus = state
            .snapshot
            .as_ref()
            .unwrap()
            .focused_workspace_id
            .clone();
        state.hits.pin_markers.push((
            Rect::new(2, 3, 1, 1),
            ClientEndpointId::Local,
            crate::api::schema::Method::WorkspaceUnpin(crate::api::schema::WorkspaceTarget {
                workspace_id: "ws_1".into(),
            }),
        ));
        let mut outcome = ClientShellInput::default();
        assert!(!state.unpin_marker_at((3, 3), &mut outcome));
        assert!(outcome.actions.is_empty());
        assert!(state.unpin_marker_at((2, 3), &mut outcome));
        assert!(
            matches!(&outcome.actions[0], ClientShellAction::Endpoint { request, .. } if matches!(&request.method, crate::api::schema::Method::WorkspaceUnpin(target) if target.workspace_id == "ws_1"))
        );
        assert_eq!(state.snapshot.as_ref().unwrap().focused_workspace_id, focus);
    }

    #[test]
    fn pin_markers_use_the_fork_ramp_and_a_bounded_green_floor() {
        assert_eq!(marker_color(0), Color::Rgb(0xf4, 0x7b, 0x7b));
        assert_eq!(marker_color(1), Color::Rgb(0xf4, 0xab, 0x7b));
        assert_eq!(marker_color(2), Color::Rgb(0xf4, 0xdc, 0x7b));
        assert_eq!(marker_color(3), Color::Rgb(0xdc, 0xf4, 0x7b));
        assert_eq!(marker_color(4), Color::Rgb(0xb5, 0xf0, 0xb0));
        assert_eq!(marker_color(100), Color::Rgb(0x4f, 0x8a, 0x4a));
    }
    #[test]
    fn pinned_spaces_lead_in_pin_order_under_manual_and_priority() {
        let mut snapshot = super::super::tests::snapshot();
        let mut second = snapshot.workspaces[0].clone();
        second.workspace_id = "second".into();
        snapshot.workspaces.push(second);
        snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
            workspace_pins: Some([("second".into(), 0)].into_iter().collect()),
            workspace_sort: Some("priority".into()),
            ..Default::default()
        });
        let entries = machine_spaces(&snapshot, &default_config(), None);
        assert_eq!(snapshot.workspaces[entries[0].index].workspace_id, "second");
        assert_eq!(entries[0].pin_rank, Some(0));
        assert_eq!(entries[0].visible_index, 0);
    }
    /// The drawn spaces as (name, jump symbol, pin rank).
    fn zero_rows(pins: &[(&str, u64)], zero: &str) -> Vec<(String, Option<char>, Option<usize>)> {
        let mut snapshot = super::super::tests::snapshot();
        let template = snapshot.workspaces.remove(0);
        for name in ["monitoring", "first", "mon", "last"] {
            snapshot.workspaces.push(ClientShellWorkspace {
                workspace_id: name.into(),
                label: name.into(),
                ..template.clone()
            });
        }
        snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
            workspace_pins: Some(
                pins.iter()
                    .map(|(name, pin)| ((*name).into(), *pin))
                    .collect(),
            ),
            ..Default::default()
        });
        let mut config = Config::default();
        config.ui.sidebar.spaces.zero = Some(zero.into());
        let keybinds = config.keybinds();
        machine_spaces(&snapshot, &ClientShellConfig::from_config(&config), None)
            .into_iter()
            .map(|entry| {
                (
                    snapshot.workspaces[entry.index].label.clone(),
                    keybinds.workspace_jump_symbol(entry.visible_index),
                    entry.pin_rank,
                )
            })
            .collect()
    }

    #[test]
    fn the_zero_space_leads_the_pins_and_the_others_count_without_it() {
        let row = |name: &str, number, rank: Option<usize>| (name.to_owned(), Some(number), rank);
        let pinned = [("first", 1), ("mon", 2), ("last", 3)];
        assert_eq!(
            zero_rows(&pinned, "mon"),
            [
                row("mon", '0', Some(0)),
                row("first", '1', Some(1)),
                row("last", '2', Some(2)),
                row("monitoring", '3', None),
            ]
        );
        assert_eq!(
            zero_rows(&pinned, "gone")[0],
            row("first", '1', Some(0)),
            "no space has the name"
        );
        assert_eq!(
            zero_rows(&[("first", 1)], "mon"),
            [
                row("first", '1', Some(0)),
                row("monitoring", '2', None),
                row("mon", '3', None),
                row("last", '4', None),
            ],
            "it is not pinned"
        );
    }

    #[test]
    fn pin_key_uses_public_id_and_never_mutates_shared_pin_fact_optimistically() {
        let mut snapshot = super::super::tests::snapshot();
        snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
            workspace_pins: Some(Default::default()),
            pane_pins: Some(Default::default()),
            ..Default::default()
        });
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(snapshot));
        let mut outcome = ClientShellInput::default();
        state.toggle_workspace_pin("ws_1".into(), &mut outcome);
        assert!(
            matches!(&outcome.actions[0],ClientShellAction::Endpoint {request,..} if matches!(&request.method,crate::api::schema::Method::WorkspacePin(target) if target.workspace_id=="ws_1"))
        );
        assert!(state
            .snapshot
            .as_ref()
            .unwrap()
            .resource_facts
            .as_ref()
            .unwrap()
            .workspace_pins
            .as_ref()
            .unwrap()
            .is_empty());
    }
    #[test]
    fn pin_and_unpin_pass_the_advertised_method_gate_for_agents_and_workspaces() {
        for pinned in [false, true] {
            let mut snapshot = super::super::tests::snapshot();
            let pins = |id: &str| -> Option<std::collections::BTreeMap<String, u64>> {
                Some(if pinned {
                    [(id.to_owned(), 0)].into_iter().collect()
                } else {
                    Default::default()
                })
            };
            snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
                workspace_pins: pins("ws_1"),
                pane_pins: pins("w1:p1"),
                ..Default::default()
            });
            let mut state =
                ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
            state.set_snapshot(Box::new(snapshot));
            // An unrestricted endpoint (methods: None) hides a missing advertisement.
            state.set_endpoint_methods(Some(
                crate::server::client_commands::supported_client_shell_method_names()
                    .iter()
                    .map(|method| (*method).to_owned())
                    .collect(),
            ));
            let mut outcome = ClientShellInput::default();
            state.toggle_workspace_pin("ws_1".into(), &mut outcome);
            state.toggle_agent_pin("w1:p1".into(), &mut outcome);
            let sent: Vec<&str> = outcome
                .actions
                .iter()
                .filter_map(|action| match action {
                    ClientShellAction::Endpoint { request, .. } => {
                        Some(crate::api::api_method_name(&request.method))
                    }
                    _ => None,
                })
                .collect();
            let expected = if pinned {
                vec!["workspace.unpin", "agent.unpin"]
            } else {
                vec!["workspace.pin", "agent.pin"]
            };
            assert_eq!(sent, expected, "pinned={pinned}");
            assert!(state.visible_endpoint_notice.is_none(), "pinned={pinned}");
        }
    }
    #[test]
    fn a_group_is_pinned_when_a_hidden_member_is_and_moves_whole() {
        let mut snapshot = super::super::tests::snapshot();
        let mut parent = snapshot.workspaces[0].clone();
        parent.workspace_id = "parent".into();
        parent.worktree = Some(crate::protocol::ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: false,
        });
        let mut child = parent.clone();
        child.workspace_id = "child".into();
        child.worktree.as_mut().unwrap().is_linked_worktree = true;
        snapshot.workspaces.extend([parent, child]);
        snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
            workspace_pins: Some([("child".into(), 0)].into_iter().collect()),
            ..Default::default()
        });
        let entries = machine_spaces(&snapshot, &default_config(), None);
        assert_eq!(
            entries
                .iter()
                .map(|e| snapshot.workspaces[e.index].workspace_id.as_str())
                .collect::<Vec<_>>(),
            vec!["parent", "child", "ws_1"]
        );
        let entries = machine_spaces(
            &snapshot,
            &default_config(),
            Some(&HashSet::from(["repo".into()])),
        );
        assert_eq!(snapshot.workspaces[entries[0].index].workspace_id, "parent");
    }

    fn agent_in(workspace: &str, pane: &str, status: &str) -> crate::protocol::ClientShellAgent {
        serde_json::from_value(serde_json::json!({
            "pane_id":pane,"workspace_id":workspace,"tab_id":"tab_1","name":null,"display_agent":null,"agent":null,"title":null,
            "terminal_title":null,"terminal_title_stripped":null,"agent_status":status,"state_change_seq":0,"state_labels":[],"tokens":[],"focused":false
        }))
        .unwrap()
    }

    /// Three spaces, one agent each: `work` working, `bg` idle with background
    /// activity, `block` blocked. Priority space sort.
    fn order_snapshot() -> ClientShellSnapshot {
        let mut snapshot = super::super::tests::snapshot();
        let template = snapshot.workspaces[0].clone();
        snapshot.workspaces.clear();
        for id in ["work", "bg", "block"] {
            let mut workspace = template.clone();
            workspace.workspace_id = id.into();
            snapshot.workspaces.push(workspace);
        }
        snapshot.agents = vec![
            agent_in("work", "p_work", "working"),
            agent_in("bg", "p_bg", "idle"),
            agent_in("block", "p_block", "blocked"),
        ];
        snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
            workspace_sort: Some("priority".into()),
            background_activity: Some([("p_bg".to_owned(), true)].into_iter().collect()),
            ..Default::default()
        });
        snapshot
    }

    fn ordered_config(line: Option<&str>) -> ClientShellConfig {
        let mut config = Config::default();
        config.ui.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
        config.ui.workspace_order = line.map(Into::into);
        config.ui.agent_panel_order = line.map(Into::into);
        ClientShellConfig::from_config(&config)
    }

    #[test]
    fn spaces_rank_by_their_best_agent_slot_in_the_order_line() {
        let snapshot = order_snapshot();
        let spaces = |line| {
            machine_spaces(&snapshot, &ordered_config(line), None)
                .iter()
                .map(|entry| snapshot.workspaces[entry.index].workspace_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(spaces(None), ["block", "work", "bg"]);
        assert_eq!(spaces(Some("background, working")), ["bg", "work", "block"]);
        assert_eq!(spaces(Some("working, background")), ["work", "bg", "block"]);
    }

    #[test]
    fn agents_rank_by_slot_and_an_unset_line_is_the_built_in_order() {
        let snapshot = order_snapshot();
        let panes = |line| {
            let mut state = ClientShellState::new(ordered_config(line));
            state.set_snapshot(Box::new(snapshot.clone()));
            let agents = state.lists().agents().rows.into_iter();
            agents
                .map(|row| row.agent.pane_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(panes(None), ["p_block", "p_work", "p_bg"]);
        assert_eq!(
            panes(Some("background, working")),
            ["p_bg", "p_work", "p_block"]
        );
        assert_eq!(
            panes(Some("working, background")),
            ["p_work", "p_bg", "p_block"]
        );
    }
}
