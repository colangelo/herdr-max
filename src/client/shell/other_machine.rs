//! Actions on a row whose machine is not the one on screen (fork issue 652).
//!
//! A right click opens the menu of every space and agent in the lists. What it does goes to the
//! row's own machine and moves nothing: the open pane stays, here and there. The server there has
//! to take actions from a window that does not show it, which it advertises; the worktree entries
//! need the window on that machine and are left out.

use super::*;
use crate::api::schema::{
    AgentTarget, Method, PaneMarkSeenParams, WorkspaceCloseParams, WorkspaceTarget,
};
use crate::protocol::endpoint::INACTIVE_SURFACE_METHODS;

/// The methods an entry of the menu needs, or `None` for one that is not offered from elsewhere.
fn methods_of(action: ClientContextMenuAction, agent: bool) -> Option<&'static [&'static str]> {
    use ClientContextMenuAction as Action;
    Some(match action {
        Action::TogglePin if agent => &["agent.pin", "agent.unpin"],
        Action::TogglePin => &["workspace.pin", "workspace.unpin"],
        Action::Rename => &["workspace.rename"],
        Action::RenamePane => &["pane.rename"],
        Action::Close => &["workspace.close"],
        Action::Appearance => &["workspace.set_appearance"],
        Action::MarkSpaceRead | Action::MarkAllRead => &["pane.mark_seen"],
        // This window's own list.
        Action::ToggleGroup => &[],
        _ => return None,
    })
}

impl ClientShellState {
    /// What `endpoint_id` last sent: the picture on screen for the active machine.
    pub(super) fn endpoint_snapshot(
        &self,
        endpoint_id: &ClientEndpointId,
    ) -> Option<&ClientShellSnapshot> {
        if endpoint_id == &self.active_endpoint_id {
            return self.snapshot.as_deref();
        }
        self.endpoints
            .iter()
            .find(|endpoint| &endpoint.endpoint_id == endpoint_id)?
            .snapshot
            .as_deref()
    }

    /// Whether `endpoint_id` takes the actions of its rows while another machine is on screen.
    pub(crate) fn set_endpoint_takes_inactive_methods(
        &mut self,
        endpoint_id: &ClientEndpointId,
        supported: bool,
    ) {
        if supported {
            self.inactive_method_endpoints.insert(endpoint_id.clone());
        } else {
            self.inactive_method_endpoints.remove(endpoint_id);
        }
    }

    /// Whether the machine takes `method` from this window without showing it.
    fn takes_from_elsewhere(&self, endpoint_id: &ClientEndpointId, method: &str) -> bool {
        self.inactive_method_endpoints.contains(endpoint_id)
            && INACTIVE_SURFACE_METHODS.contains(&method)
            && self.endpoint_lists_method(endpoint_id, method)
    }

    /// Opens the menu of a row of another machine, or says why there is none.
    pub(super) fn open_menu_elsewhere(
        &mut self,
        endpoint_id: ClientEndpointId,
        target: Option<ClientContextMenuTarget>,
        x: u16,
        y: u16,
    ) {
        if !self.endpoint_is_online(&endpoint_id) {
            self.refuse_elsewhere(&endpoint_id, "the machine is away".into());
            return;
        }
        if !self.inactive_method_endpoints.contains(&endpoint_id) {
            self.refuse_elsewhere(
                &endpoint_id,
                "its Herdr takes no action from here. Update it, or open a pane there first".into(),
            );
            return;
        }
        let Some(target) = target else {
            return;
        };
        let agent = matches!(target, ClientContextMenuTarget::Agent { .. });
        let offered = target
            .items()
            .iter()
            .map(|item| item.action)
            .filter(|action| {
                methods_of(*action, agent).is_some_and(|methods| {
                    methods
                        .iter()
                        .all(|method| self.takes_from_elsewhere(&endpoint_id, method))
                })
            })
            .collect::<Vec<_>>();
        if offered.is_empty() {
            return;
        }
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Elsewhere {
                endpoint_id,
                row: Box::new(target),
                offered,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn activate_menu_elsewhere(
        &mut self,
        endpoint_id: ClientEndpointId,
        row: ClientContextMenuTarget,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use ClientContextMenuAction as Action;
        match (row, action) {
            (_, Action::MarkAllRead) => self.mark_seen_on(&endpoint_id, None, outcome),
            (
                ClientContextMenuTarget::Workspace {
                    workspace_id,
                    pinned,
                    close_group,
                    ..
                },
                action,
            ) => match action {
                Action::MarkSpaceRead => {
                    self.mark_seen_on(&endpoint_id, Some(workspace_id), outcome);
                }
                Action::TogglePin => {
                    let target = WorkspaceTarget { workspace_id };
                    let method = if pinned == Some(true) {
                        Method::WorkspaceUnpin(target)
                    } else {
                        Method::WorkspacePin(target)
                    };
                    self.push_method_to(&endpoint_id, method, outcome);
                }
                Action::Rename => {
                    let snapshot = self.endpoint_snapshot(&endpoint_id);
                    let label = snapshot.and_then(|snapshot| {
                        let mut workspaces = snapshot.workspaces.iter();
                        workspaces
                            .find(|workspace| workspace.workspace_id == workspace_id)
                            .map(|workspace| workspace.label.clone())
                    });
                    if let Some(label) = label {
                        self.open_rename_elsewhere(
                            endpoint_id,
                            "rename workspace",
                            TextEditor::new(&label, false),
                            ClientRenameTarget::Workspace { workspace_id },
                        );
                    }
                }
                Action::Appearance => self.open_space_appearance_on(&endpoint_id, &workspace_id),
                Action::Close if self.config.confirm_close => {
                    self.open_close_confirmation(
                        Some(endpoint_id),
                        workspace_id,
                        None,
                        Some(close_group),
                    );
                }
                Action::Close => {
                    self.close_workspace_on(&endpoint_id, workspace_id, close_group, outcome);
                }
                Action::ToggleGroup => {
                    self.toggle_workspace_group(&endpoint_id, &workspace_id, outcome);
                }
                _ => {}
            },
            (
                ClientContextMenuTarget::Agent {
                    pane_id, pinned, ..
                },
                Action::TogglePin,
            ) => {
                let target = AgentTarget { target: pane_id };
                let method = if pinned == Some(true) {
                    Method::AgentUnpin(target)
                } else {
                    Method::AgentPin(target)
                };
                self.push_method_to(&endpoint_id, method, outcome);
            }
            (ClientContextMenuTarget::Agent { pane_id, .. }, Action::RenamePane) => {
                let snapshot = self.endpoint_snapshot(&endpoint_id);
                let label = snapshot.and_then(|snapshot| {
                    let mut panes = snapshot.panes.iter();
                    panes.find(|pane| pane.pane_id == pane_id)?.label.clone()
                });
                self.open_rename_elsewhere(
                    endpoint_id,
                    "rename pane",
                    TextEditor::new(label.as_deref().unwrap_or_default(), label.is_none()),
                    ClientRenameTarget::Pane { pane_id },
                );
            }
            _ => {}
        }
    }

    fn open_rename_elsewhere(
        &mut self,
        endpoint_id: ClientEndpointId,
        title: &'static str,
        input: TextEditor,
        target: ClientRenameTarget,
    ) {
        self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            title,
            input,
            target: ClientRenameTarget::Elsewhere {
                endpoint_id,
                target: Box::new(target),
            },
        }));
    }

    pub(super) fn close_workspace_on(
        &mut self,
        endpoint_id: &ClientEndpointId,
        workspace_id: String,
        close_group: bool,
        outcome: &mut ClientShellInput,
    ) {
        let method = Method::WorkspaceClose(WorkspaceCloseParams {
            workspace_id,
            close_group,
            force: false,
        });
        self.push_method_to(endpoint_id, method, outcome);
    }

    /// Acknowledge locally, then ask the server, so the JSON API agrees.
    pub(super) fn mark_seen_on(
        &mut self,
        endpoint_id: &ClientEndpointId,
        workspace_id: Option<String>,
        outcome: &mut ClientShellInput,
    ) {
        self.acknowledge_agents_locally(endpoint_id, workspace_id.as_deref());
        let method = Method::PaneMarkSeen(PaneMarkSeenParams { workspace_id });
        self.push_method_to(endpoint_id, method, outcome);
    }

    /// Sends `method` to `endpoint_id`, whether or not it is on screen. A machine that is away or
    /// does not take it gives a notice.
    pub(super) fn push_method_to(
        &mut self,
        endpoint_id: &ClientEndpointId,
        method: Method,
        outcome: &mut ClientShellInput,
    ) {
        if endpoint_id == &self.active_endpoint_id {
            self.push_endpoint_method(method, outcome);
            return;
        }
        outcome.repaint = true;
        if !self.endpoint_is_online(endpoint_id) {
            self.refuse_elsewhere(endpoint_id, "the machine is away; nothing was done".into());
            return;
        }
        let method_name = crate::api::api_method_name(&method);
        if !self.takes_from_elsewhere(endpoint_id, method_name) {
            self.refuse_elsewhere(
                endpoint_id,
                format!("its Herdr does not take {method_name} from here; nothing was done"),
            );
            return;
        }
        let Some(boot_id) = self
            .endpoint_snapshot(endpoint_id)
            .map(|snapshot| snapshot.boot_id.clone())
        else {
            return;
        };
        let request_id = format!("client-shell:{}", self.next_request_id);
        self.next_request_id = self.next_request_id.saturating_add(1);
        self.pending_requests.insert(
            request_id.clone(),
            PendingEndpointRequest {
                boot_id: boot_id.clone(),
                method_name: method_name.to_owned(),
                confirmation_workspace_id: None,
                force_target: super::force_confirm::force_target_for(&method),
                kind: PendingEndpointKind::Elsewhere {
                    endpoint_id: endpoint_id.clone(),
                },
            },
        );
        outcome.actions.push(ClientShellAction::Endpoint {
            endpoint_id: endpoint_id.clone(),
            boot_id,
            request: Box::new(crate::api::schema::Request {
                id: request_id,
                method,
            }),
            view: None,
        });
    }

    /// Whether `request_id` went to a machine that was not on screen: its answer counts there too.
    pub(crate) fn request_is_elsewhere(&self, request_id: &str) -> bool {
        self.pending_requests
            .get(request_id)
            .is_some_and(|pending| matches!(pending.kind, PendingEndpointKind::Elsewhere { .. }))
    }

    /// The answer of a machine that was not on screen: a failure is told with its name.
    pub(super) fn finish_elsewhere(
        &mut self,
        endpoint_id: ClientEndpointId,
        force_target: Option<ClientForceTarget>,
        result: Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        let Err(error) = result else {
            return (false, Vec::new());
        };
        let mut outcome = ClientShellInput::default();
        match force_target {
            // As on the machine on screen: who closes a space with open todos has chosen so.
            Some(ClientForceTarget::WorkspaceClose {
                workspace_id,
                close_group,
            }) if error.code.as_deref() == Some("confirmation_required")
                && super::force_confirm::refused_open_todo_count(&error.message).is_some() =>
            {
                let method = Method::WorkspaceClose(WorkspaceCloseParams {
                    workspace_id,
                    close_group,
                    force: true,
                });
                self.push_method_to(&endpoint_id, method, &mut outcome);
            }
            _ => self.refuse_elsewhere(&endpoint_id, error.message),
        }
        (true, outcome.actions)
    }

    fn refuse_elsewhere(&mut self, endpoint_id: &ClientEndpointId, why: String) {
        let body = format!("{}: {why}.", self.endpoint_label(endpoint_id));
        let body = body.replace("..", ".");
        self.push_endpoint_notice(
            ClientEndpointNoticeKind::Rejected,
            "other_machine",
            "Action unavailable",
            body,
        );
    }
}
