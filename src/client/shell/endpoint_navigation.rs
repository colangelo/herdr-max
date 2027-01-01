use super::*;

impl ClientShellState {
    /// The space row at `point`, of any machine.
    pub(super) fn workspace_row_at(&self, point: (u16, u16)) -> Option<(ClientEndpointId, String)> {
        self.hits
            .workspaces
            .iter()
            .find(|hit| super::contains(hit.rect, point))
            .map(|hit| (hit.endpoint_id.clone(), hit.workspace_id.clone()))
    }

    /// The agent row at `point`, of any machine.
    pub(super) fn agent_row_at(&self, point: (u16, u16)) -> Option<(ClientEndpointId, String)> {
        let mut listed = self.hits.endpoint_agents.iter();
        listed
            .find(|(rect, _, _)| super::contains(*rect, point))
            .map(|(_, endpoint_id, pane_id)| (endpoint_id.clone(), pane_id.clone()))
            .or_else(|| {
                let mut listed = self.hits.agents.iter();
                listed
                    .find(|(rect, _)| super::contains(*rect, point))
                    .map(|(_, pane_id)| (self.active_endpoint_id.clone(), pane_id.clone()))
            })
    }

    pub(super) fn endpoint_workspace_is_draggable(&self, press: &ClientWorkspacePress) -> bool {
        press.endpoint_id == self.active_endpoint_id
            && self
                .snapshot
                .as_deref()
                .and_then(|snapshot| {
                    snapshot
                        .workspaces
                        .iter()
                        .find(|workspace| workspace.workspace_id == press.workspace_id)
                })
                .is_some_and(|workspace| {
                    !workspace
                        .worktree
                        .as_ref()
                        .is_some_and(|worktree| worktree.is_linked_worktree)
                })
    }

    pub(super) fn finish_endpoint_workspace_press(
        &mut self,
        press: ClientWorkspacePress,
        outcome: &mut ClientShellInput,
    ) {
        self.focus_or_activate(
            press.endpoint_id,
            ClientEndpointFocusTarget::Workspace(press.workspace_id),
            outcome,
        );
    }

    pub(super) fn handle_endpoint_machine_click(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(hit) = self
            .hits
            .machines
            .iter()
            .find(|hit| super::contains(hit.rect, point))
        else {
            return false;
        };
        let endpoint_id = hit.endpoint_id.clone();
        let collapse_toggle = super::contains(hit.collapse_toggle, point);
        if collapse_toggle
            || (endpoint_id == self.active_endpoint_id
                && (endpoint_id.is_local()
                    || self.endpoint_is_online(&endpoint_id)
                    || self.endpoint_status(&endpoint_id) == Some(ClientEndpointStatus::Disabled)))
        {
            if !self.collapsed_endpoints.remove(&endpoint_id) {
                self.collapsed_endpoints.insert(endpoint_id.clone());
            }
            outcome.repaint = true;
            if !collapse_toggle && endpoint_id.is_local() {
                self.activate_endpoint(endpoint_id, outcome);
            }
        } else if endpoint_id.is_local() || self.endpoint_is_online(&endpoint_id) {
            outcome.actions.push(ClientShellAction::ActivateEndpoint {
                endpoint_id,
                target: None,
            });
        } else {
            self.select_unready_machine(&endpoint_id, outcome);
        }
        true
    }

    pub(super) fn handle_endpoint_agent_click(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some((endpoint_id, pane_id)) = self
            .hits
            .endpoint_agents
            .iter()
            .find(|(rect, _, _)| super::contains(*rect, point))
            .map(|(_, endpoint_id, pane_id)| (endpoint_id.clone(), pane_id.clone()))
        else {
            return false;
        };
        self.focus_or_activate(
            endpoint_id,
            ClientEndpointFocusTarget::Pane(pane_id),
            outcome,
        );
        true
    }

    pub(super) fn handle_endpoint_navigation(
        &mut self,
        action: crate::input::KeybindAction,
        outcome: &mut ClientShellInput,
    ) -> bool {
        use crate::input::KeybindAction;
        if !self.multi_endpoint_active() {
            return false;
        }
        if action == KeybindAction::LastPane {
            let Some((endpoint_id, pane_id)) = self
                .last_pane()
                .filter(|(endpoint_id, _)| *endpoint_id != self.active_endpoint_id)
            else {
                return false;
            };
            self.focus_or_activate(
                endpoint_id,
                ClientEndpointFocusTarget::Pane(pane_id),
                outcome,
            );
            return true;
        }
        let mut lists = self.lists();
        let target = |row: super::list_order::ListedSpace<'_>| {
            let endpoint = &self.endpoints[row.machine.index];
            (
                endpoint.endpoint_id.clone(),
                row.workspace().workspace_id.clone(),
            )
        };
        if let (KeybindAction::SwitchWorkspace(index), true) = (action, lists.merged()) {
            // The merged list's own numbers, across machines (fork issue 420).
            let mut rows = lists.merged_spaces().into_iter().flatten();
            let Some((endpoint_id, workspace_id)) = rows
                .find(|row| row.entry.visible_index == index)
                .map(target)
            else {
                return true;
            };
            if self.focus_or_activate(
                endpoint_id.clone(),
                ClientEndpointFocusTarget::Workspace(workspace_id.clone()),
                outcome,
            ) && endpoint_id == self.active_endpoint_id
            {
                self.reveal_workspace(&workspace_id);
            }
            return true;
        }
        if matches!(
            action,
            KeybindAction::PreviousWorkspace | KeybindAction::NextWorkspace
        ) {
            if !lists.merged() {
                // The step from machine to machine also goes to what a group hides.
                lists.collapsed = super::list_order::CollapsedGroups::None;
            }
            let rows = lists.reachable_spaces().into_iter();
            let workspaces = rows.map(target).collect::<Vec<_>>();
            if workspaces.is_empty() {
                return true;
            }
            let focused = self
                .snapshot
                .as_deref()
                .and_then(|snapshot| snapshot.focused_workspace_id.as_deref());
            let current = workspaces.iter().position(|(endpoint_id, workspace_id)| {
                endpoint_id == &self.active_endpoint_id && Some(workspace_id.as_str()) == focused
            });
            let next = match (current, action) {
                (Some(index), KeybindAction::PreviousWorkspace) => {
                    (index + workspaces.len() - 1) % workspaces.len()
                }
                (Some(index), KeybindAction::NextWorkspace) => (index + 1) % workspaces.len(),
                (None, KeybindAction::PreviousWorkspace) => workspaces.len() - 1,
                (None, KeybindAction::NextWorkspace) => 0,
                _ => unreachable!("endpoint workspace navigation"),
            };
            let (endpoint_id, workspace_id) = workspaces[next].clone();
            self.focus_or_activate(
                endpoint_id,
                ClientEndpointFocusTarget::Workspace(workspace_id),
                outcome,
            );
            return true;
        }
        if matches!(
            action,
            KeybindAction::PreviousAgent | KeybindAction::NextAgent | KeybindAction::FocusAgent(_)
        ) {
            let agents = if matches!(action, KeybindAction::FocusAgent(_)) {
                self.lists().numbered_agents()
            } else {
                self.lists().reachable_agents()
            };
            if agents.is_empty() {
                return true;
            }
            let next = match action {
                KeybindAction::FocusAgent(index) => {
                    if index >= agents.len() {
                        return true;
                    }
                    index
                }
                KeybindAction::PreviousAgent | KeybindAction::NextAgent => {
                    let focused = self
                        .snapshot
                        .as_deref()
                        .and_then(|snapshot| snapshot.focused_pane_id.as_deref());
                    let current = agents.iter().position(|row| {
                        self.endpoints[row.machine.index].endpoint_id == self.active_endpoint_id
                            && Some(row.agent.pane_id.as_str()) == focused
                    });
                    match (current, action) {
                        (Some(index), KeybindAction::PreviousAgent) => {
                            (index + agents.len() - 1) % agents.len()
                        }
                        (Some(index), KeybindAction::NextAgent) => (index + 1) % agents.len(),
                        (None, KeybindAction::PreviousAgent) => agents.len() - 1,
                        _ => 0,
                    }
                }
                _ => unreachable!("endpoint agent navigation"),
            };
            let target = &agents[next];
            let endpoint_id = self.endpoints[target.machine.index].endpoint_id.clone();
            let pane_id = target.agent.pane_id.clone();
            if self.focus_or_activate(
                endpoint_id.clone(),
                ClientEndpointFocusTarget::Pane(pane_id.clone()),
                outcome,
            ) {
                if endpoint_id == self.active_endpoint_id {
                    self.reveal_endpoint_agent(&endpoint_id, &pane_id, self.hits.agent_body.height);
                } else {
                    self.pending_agent_reveal = Some((endpoint_id, pane_id));
                }
                outcome.repaint = true;
            }
            return true;
        }
        false
    }

    /// Selecting a machine that is waiting to reconnect asks for an attempt now.
    pub(super) fn select_unready_machine(
        &mut self,
        endpoint_id: &ClientEndpointId,
        outcome: &mut ClientShellInput,
    ) {
        if !self.retry_machine(endpoint_id) {
            let label = self.endpoint_label(endpoint_id).to_owned();
            self.receive_endpoint_unavailable(format!("{label} is not ready"));
        }
        outcome.repaint = true;
    }

    pub(super) fn activate_endpoint(
        &mut self,
        endpoint_id: ClientEndpointId,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.pending_workspace_highlight = None;
        self.pending_agent_reveal = None;
        let online = self.endpoint_is_online(&endpoint_id);
        if !online && !endpoint_id.is_local() {
            self.select_unready_machine(&endpoint_id, outcome);
            return false;
        }
        if (endpoint_id.is_local() && (self.multi_endpoint_active() || !online))
            || endpoint_id != self.active_endpoint_id
        {
            outcome.actions.push(ClientShellAction::ActivateEndpoint {
                endpoint_id,
                target: None,
            });
        }
        true
    }

    pub(super) fn focus_or_activate(
        &mut self,
        endpoint_id: ClientEndpointId,
        target: ClientEndpointFocusTarget,
        outcome: &mut ClientShellInput,
    ) -> bool {
        #[cfg(windows)]
        if !self.notification_target_is_current(&endpoint_id, &target) {
            return false;
        }
        self.pending_workspace_highlight = None;
        self.pending_agent_reveal = None;
        let online = self.endpoint_is_online(&endpoint_id);
        if !online && !endpoint_id.is_local() {
            self.select_unready_machine(&endpoint_id, outcome);
            return false;
        }
        // Local can still be displayed while a remote activation is pending.
        // Route explicit selections through the runtime so they can cancel that handoff.
        if endpoint_id == self.active_endpoint_id
            && !(endpoint_id.is_local() && (self.multi_endpoint_active() || !online))
        {
            let method = match target {
                ClientEndpointFocusTarget::Workspace(workspace_id) => {
                    crate::api::schema::Method::WorkspaceFocus(
                        crate::api::schema::WorkspaceTarget { workspace_id },
                    )
                }
                ClientEndpointFocusTarget::Tab(tab_id) => {
                    crate::api::schema::Method::TabFocus(crate::api::schema::TabTarget { tab_id })
                }
                ClientEndpointFocusTarget::Pane(pane_id) => {
                    crate::api::schema::Method::PaneFocus(crate::api::schema::PaneTarget {
                        pane_id,
                    })
                }
                #[cfg(windows)]
                ClientEndpointFocusTarget::Notification { pane_id, .. } => {
                    crate::api::schema::Method::PaneFocus(crate::api::schema::PaneTarget {
                        pane_id,
                    })
                }
            };
            self.push_endpoint_method(method, outcome);
        } else {
            if endpoint_id == self.active_endpoint_id {
                self.begin_switch(super::switch_hold::place_target(&target), None);
            }
            outcome.actions.push(ClientShellAction::ActivateEndpoint {
                endpoint_id,
                target: Some(target),
            });
        }
        true
    }
}
