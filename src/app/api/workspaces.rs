use std::path::PathBuf;

use crate::api::schema::{
    EventData, EventEnvelope, EventKind, ResponseResult, WorkspaceCloseParams,
    WorkspaceCreateParams, WorkspaceMoveBlockParams, WorkspaceMoveParams, WorkspaceRenameParams,
    WorkspaceReportMetadataParams, WorkspaceSaveAppearanceParams, WorkspaceSetAppearanceParams,
    WorkspaceTarget,
};
use crate::app::App;

use super::super::api_helpers::{normalize_metadata_source, normalize_metadata_ttl};
use super::responses::{encode_error, encode_success};

impl App {
    pub(super) fn handle_workspace_list(&mut self, id: String) -> String {
        encode_success(
            id,
            ResponseResult::WorkspaceList {
                workspaces: self.workspace_list_info(),
            },
        )
    }

    pub(super) fn handle_workspace_get(&mut self, id: String, target: WorkspaceTarget) -> String {
        let Some(index) = self.parse_workspace_id(&target.workspace_id) else {
            return workspace_not_found(id, &target.workspace_id);
        };
        let Some(_) = self.state.workspaces.get(index) else {
            return workspace_not_found(id, &target.workspace_id);
        };

        encode_success(
            id,
            ResponseResult::WorkspaceInfo {
                workspace: self.workspace_info(index),
            },
        )
    }

    pub(super) fn handle_workspace_create(
        &mut self,
        id: String,
        params: WorkspaceCreateParams,
    ) -> String {
        let source_workspace_index = if params.cwd.is_some() {
            None
        } else {
            match params.source_workspace_id.as_deref() {
                Some(workspace_id) => match self
                    .parse_workspace_id(workspace_id)
                    .filter(|index| self.state.workspaces.get(*index).is_some())
                {
                    Some(index) => Some(index),
                    None => return workspace_not_found(id, workspace_id),
                },
                None => self.workspace_creation_source(),
            }
        };
        let machine_cwd = params.cwd.clone();
        // With `on`, `cwd` names a folder on the machine: it goes there only,
        // and the workspace's folder here is a new one's (security review M1).
        let on_machine = params.on.is_some();
        let cwd = params
            .cwd
            .filter(|_| !on_machine)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                source_workspace_index.map_or_else(
                    || self.resolve_new_terminal_cwd(None),
                    |index| self.resolved_new_workspace_cwd_from(index),
                )
            });
        let extra_env = match super::env::normalize_launch_env(params.env)
            .and_then(|env| super::env::launch_extra(env, params.on, machine_cwd.as_deref()))
        {
            Ok(env) => env,
            Err((code, message)) => return encode_error(id, &code, message),
        };
        match self.create_workspace_with_launch_env(cwd, params.focus, extra_env) {
            Ok(index) => {
                if let Some(label) = params.label {
                    if let Some(workspace) = self.state.workspaces.get_mut(index) {
                        workspace.set_custom_name(label);
                        crate::logging::workspace_renamed(&workspace.id);
                    }
                }
                self.emit_workspace_open_events(index);
                encode_success(
                    id,
                    self.workspace_created_result(index)
                        .expect("new workspace should produce a complete create response"),
                )
            }
            Err(err) => encode_error(id, "workspace_create_failed", err.to_string()),
        }
    }

    pub(super) fn handle_workspace_focus(&mut self, id: String, target: WorkspaceTarget) -> String {
        let Some(index) = self.parse_workspace_id(&target.workspace_id) else {
            return workspace_not_found(id, &target.workspace_id);
        };
        if self.state.workspaces.get(index).is_none() {
            return workspace_not_found(id, &target.workspace_id);
        }
        self.state.switch_workspace(index);

        encode_success(
            id,
            ResponseResult::WorkspaceInfo {
                workspace: self.workspace_info(index),
            },
        )
    }

    pub(super) fn handle_workspace_pin(
        &mut self,
        id: String,
        target: WorkspaceTarget,
        pin: bool,
    ) -> String {
        let Some(index) = self.parse_workspace_id(&target.workspace_id) else {
            return workspace_not_found(id, &target.workspace_id);
        };
        if self.state.workspaces.get(index).is_none() {
            return workspace_not_found(id, &target.workspace_id);
        }
        if pin {
            self.state.pin_workspace(index);
        } else {
            self.state.unpin_workspace(index);
        }

        encode_success(
            id,
            ResponseResult::WorkspaceInfo {
                workspace: self.workspace_info(index),
            },
        )
    }

    /// `workspace.set_appearance` (fork issue 528): `clear` first, then each
    /// given part (`""` clears it). A bad value refuses the whole call. A
    /// change of one part starts from the look shown, and a look equal to the
    /// repo's is no choice, so the space keeps following the repo's file.
    pub(super) fn handle_workspace_set_appearance(
        &mut self,
        id: String,
        params: WorkspaceSetAppearanceParams,
    ) -> String {
        let Some(index) = self.parse_workspace_id(&params.workspace_id) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        let Some(ws) = self.state.workspaces.get(index) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        let shown = ws.shown_appearance().filter(|_| !params.clear).cloned();
        let next = match changed_appearance(shown, params.glyph, params.color) {
            Ok(next) => next,
            Err(error) => return invalid_appearance(id, error),
        };
        let changed = self.state.workspaces.get_mut(index).is_some_and(|ws| {
            let own = Some(next).filter(|next| ws.repo_settings.appearance.as_ref() != Some(next));
            ws.set_appearance(own)
        });
        if changed {
            self.state.mark_session_dirty();
            self.emit_workspace_updated(index);
        }

        encode_success(
            id,
            ResponseResult::WorkspaceInfo {
                workspace: self.workspace_info(index),
            },
        )
    }

    /// `workspace.save_appearance` (fork issue 562): write the look shown,
    /// with the given parts changed, and a name given by hand to the repo's
    /// `.herdr/settings.toml`. The space then follows the file.
    pub(super) fn handle_workspace_save_appearance(
        &mut self,
        id: String,
        params: WorkspaceSaveAppearanceParams,
    ) -> String {
        let Some(index) = self.parse_workspace_id(&params.workspace_id) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        let Some(ws) = self.state.workspaces.get(index) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        let shown = ws.shown_appearance().cloned();
        let next = match changed_appearance(shown, params.glyph, params.color) {
            Ok(next) if next.is_empty() => {
                return encode_error(
                    id,
                    "nothing_to_save",
                    "the workspace has no icon and no colour",
                );
            }
            Ok(next) => next,
            Err(error) => return invalid_appearance(id, error),
        };
        let root = ws
            .resolved_identity_cwd_from(&self.state.terminals, &self.terminal_runtimes)
            .and_then(|cwd| crate::workspace::git_space_metadata(&cwd))
            .map(|space| space.repo_root);
        let Some(root) = root else {
            return encode_error(
                id,
                "not_a_git_repository",
                "the workspace is not in a Git repository",
            );
        };
        let name = ws.custom_name.as_deref();
        if let Err(problem) = crate::workspace::repo_settings::save(&root, name, &next) {
            return encode_error(id, "save_failed", problem);
        }
        if let Some(ws) = self.state.workspaces.get_mut(index) {
            ws.repo_settings.appearance = Some(next);
            ws.set_appearance(None);
        }
        self.state.mark_session_dirty();
        self.emit_workspace_updated(index);
        // Other spaces of this repo, and the name, come from the file.
        self.request_git_identity_refresh(std::time::Instant::now());

        encode_success(
            id,
            ResponseResult::WorkspaceInfo {
                workspace: self.workspace_info(index),
            },
        )
    }

    pub(super) fn handle_workspace_rename(
        &mut self,
        id: String,
        params: WorkspaceRenameParams,
    ) -> String {
        let Some(index) = self.parse_workspace_id(&params.workspace_id) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        let Some(ws) = self.state.workspaces.get_mut(index) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        ws.set_custom_name(params.label.clone());
        crate::logging::workspace_renamed(&ws.id);
        self.schedule_session_save();
        self.emit_event(EventEnvelope {
            event: EventKind::WorkspaceRenamed,
            data: EventData::WorkspaceRenamed {
                workspace_id: self.public_workspace_id(index),
                label: params.label,
            },
        });

        encode_success(
            id,
            ResponseResult::WorkspaceInfo {
                workspace: self.workspace_info(index),
            },
        )
    }

    pub(super) fn handle_workspace_move(
        &mut self,
        id: String,
        params: WorkspaceMoveParams,
    ) -> String {
        let Some(index) = self.parse_workspace_id(&params.workspace_id) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        if self.state.workspaces.get(index).is_none() {
            return workspace_not_found(id, &params.workspace_id);
        }
        if params.insert_index > self.state.workspaces.len() {
            return encode_error(
                id,
                "workspace_move_failed",
                format!("insert_index {} is out of bounds", params.insert_index),
            );
        }

        let workspace_id = self.public_workspace_id(index);
        let insert_index = params.insert_index;
        let moved = self.state.move_workspace(index, insert_index);
        let workspaces = self.workspace_list_info();
        if moved {
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceMoved,
                data: EventData::WorkspaceMoved {
                    workspace_id,
                    insert_index,
                    workspaces: workspaces.clone(),
                },
            });
        }

        encode_success(id, ResponseResult::WorkspaceList { workspaces })
    }

    pub(super) fn handle_workspace_move_block(
        &mut self,
        id: String,
        params: WorkspaceMoveBlockParams,
    ) -> String {
        if params.workspace_ids.is_empty() {
            return encode_error(
                id,
                "workspace_move_block_failed",
                "workspace_ids must not be empty",
            );
        }

        let mut workspace_ids = Vec::with_capacity(params.workspace_ids.len());
        let mut seen_ids = std::collections::HashSet::new();
        for requested_id in &params.workspace_ids {
            let Some(index) = self.parse_workspace_id(requested_id) else {
                return workspace_not_found(id, requested_id);
            };
            let Some(workspace) = self.state.workspaces.get(index) else {
                return workspace_not_found(id, requested_id);
            };
            if !seen_ids.insert(workspace.id.clone()) {
                return encode_error(
                    id,
                    "workspace_move_block_failed",
                    format!("workspace {requested_id} appears more than once"),
                );
            }
            workspace_ids.push(workspace.id.clone());
        }

        let before_workspace_id = match params.before_workspace_id {
            Some(requested_id) => {
                let Some(index) = self.parse_workspace_id(&requested_id) else {
                    return workspace_not_found(id, &requested_id);
                };
                let Some(workspace) = self.state.workspaces.get(index) else {
                    return workspace_not_found(id, &requested_id);
                };
                if seen_ids.contains(&workspace.id) {
                    return encode_error(
                        id,
                        "workspace_move_block_failed",
                        "before_workspace_id must not be part of workspace_ids",
                    );
                }
                Some(workspace.id.clone())
            }
            None => None,
        };

        let moved = self
            .state
            .move_workspace_block(&workspace_ids, before_workspace_id.as_deref());
        let workspaces = self.workspace_list_info();
        if moved {
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceReordered,
                data: EventData::WorkspaceReordered {
                    workspace_ids,
                    before_workspace_id,
                    workspaces: workspaces.clone(),
                },
            });
        }

        encode_success(id, ResponseResult::WorkspaceList { workspaces })
    }

    pub(super) fn handle_workspace_report_metadata(
        &mut self,
        id: String,
        params: WorkspaceReportMetadataParams,
    ) -> String {
        let Some(index) = self.parse_workspace_id(&params.workspace_id) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        let source = match normalize_metadata_source(params.source) {
            Ok(source) => source,
            Err(message) => return encode_error(id, "invalid_metadata_source", message),
        };
        let ttl = match normalize_metadata_ttl(params.ttl_ms) {
            Ok(ttl) => ttl,
            Err(message) => return encode_error(id, "invalid_metadata_ttl", message),
        };
        let tokens = match super::super::api_helpers::normalize_metadata_tokens(params.tokens) {
            Ok(tokens) => tokens,
            Err(message) => return encode_error(id, "invalid_metadata_token", message),
        };
        let Some(workspace) = self.state.workspaces.get_mut(index) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        if !crate::metadata_tokens::sequence_is_fresh(
            &workspace.metadata_token_sequences,
            &source,
            params.seq,
        ) {
            return encode_success(id, ResponseResult::Ok {});
        }
        if workspace.metadata_tokens.key_count_after_patch(&tokens)
            > super::super::api_helpers::MAX_METADATA_TOKEN_KEYS_PER_RESOURCE
        {
            return encode_error(
                id,
                "metadata_token_limit",
                format!(
                    "workspace metadata may contain at most {} tokens",
                    super::super::api_helpers::MAX_METADATA_TOKEN_KEYS_PER_RESOURCE
                ),
            );
        }
        match crate::metadata_tokens::accept_sequence(
            &mut workspace.metadata_token_sequences,
            &source,
            params.seq,
        ) {
            Ok(true) => {}
            Ok(false) => return encode_success(id, ResponseResult::Ok {}),
            Err(()) => {
                return encode_error(
                    id,
                    "metadata_sequence_source_limit",
                    format!(
                        "workspace metadata may track at most {} sequenced sources",
                        crate::metadata_tokens::MAX_SEQUENCE_SOURCES
                    ),
                );
            }
        }
        let changed = workspace
            .metadata_tokens
            .patch(tokens, ttl, std::time::Instant::now());
        if changed {
            self.sync_agent_metadata_deadline();
            self.emit_workspace_token_updated(index);
            // Tokens are not saved, but the herdr-max document carries them
            // (core-phase4 D4).
            self.state.core_spaces_dirty = true;
        }
        encode_success(id, ResponseResult::Ok {})
    }

    pub(super) fn handle_workspace_close(
        &mut self,
        id: String,
        params: WorkspaceCloseParams,
    ) -> String {
        let Some(index) = self.parse_workspace_id(&params.workspace_id) else {
            return workspace_not_found(id, &params.workspace_id);
        };
        if self.state.workspaces.get(index).is_none() {
            return workspace_not_found(id, &params.workspace_id);
        }
        let close_indices = if params.close_group {
            self.state.workspace_group_close_indices(index)
        } else {
            self.state.workspace_close_indices(index)
        };
        if let Err(response) = self.require_restored_group_close_ready(&id, &close_indices) {
            return response;
        }
        if close_indices.len() >= 2 && !params.close_group {
            return encode_error(
                id,
                "workspace_group_close_required",
                "workspace has linked worktree workspaces; use --group (close_group=true in the API) to close the group",
            );
        }
        let panes = self.panes_in_workspaces(&close_indices);
        let dropped = self.open_todos_in(panes);
        // Only the TUI's own close skips this; it never asked about todos.
        if !params.force && !dropped.is_empty() {
            return super::panes::open_todos_refusal(id, "this workspace", &dropped);
        }
        let closed_workspaces = close_indices
            .iter()
            .map(|index| {
                (
                    self.public_workspace_id(*index),
                    self.workspace_info(*index),
                )
            })
            .collect::<Vec<_>>();
        self.state.selected = index;
        self.state.close_workspaces(close_indices);
        self.shutdown_detached_terminal_runtimes();
        for (workspace_id, workspace) in closed_workspaces {
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceClosed,
                data: EventData::WorkspaceClosed {
                    workspace_id,
                    workspace: Some(workspace),
                },
            });
        }

        super::panes::closed_response(id, params.force, dropped)
    }

    fn workspace_list_info(&self) -> Vec<crate::api::schema::WorkspaceInfo> {
        self.state
            .workspaces
            .iter()
            .enumerate()
            .map(|(idx, _)| self.workspace_info(idx))
            .collect()
    }
}

fn workspace_not_found(id: String, workspace_id: &str) -> String {
    encode_error(
        id,
        "workspace_not_found",
        format!("workspace {workspace_id} not found"),
    )
}

/// One part of an appearance from the API: `""` clears it, anything else is
/// validated and stored trimmed.
fn appearance_part(
    value: &str,
    validate: fn(&str) -> Result<(), crate::workspace::appearance::AppearanceError>,
) -> Result<Option<String>, crate::workspace::appearance::AppearanceError> {
    if value.is_empty() {
        return Ok(None);
    }
    validate(value)?;
    Ok(Some(value.trim().to_string()))
}

/// `shown` with each given part changed.
fn changed_appearance(
    shown: Option<crate::workspace::SpaceAppearance>,
    glyph: Option<String>,
    color: Option<String>,
) -> Result<crate::workspace::SpaceAppearance, crate::workspace::appearance::AppearanceError> {
    use crate::workspace::appearance::{validate_color, validate_glyph};
    let mut next = shown.unwrap_or_default();
    if let Some(glyph) = glyph {
        next.glyph = appearance_part(&glyph, validate_glyph)?;
    }
    if let Some(color) = color {
        next.color = appearance_part(&color, validate_color)?;
    }
    Ok(next)
}

fn invalid_appearance(id: String, error: crate::workspace::appearance::AppearanceError) -> String {
    encode_error(id, "invalid_appearance", error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::schema::{ErrorResponse, SuccessResponse},
        config::Config,
        workspace::Workspace,
    };

    fn app_with_workspaces(labels: &[&str]) -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = labels
            .iter()
            .map(|label| Workspace::test_new(label))
            .collect();
        app.state.active = Some(0);
        app.state.selected = 0;
        app
    }

    fn pin_call(app: &mut App, index: usize, pin: bool) -> SuccessResponse {
        let target = WorkspaceTarget {
            workspace_id: app.public_workspace_id(index),
        };
        let response = app.handle_workspace_pin("req".into(), target, pin);
        serde_json::from_str(&response).expect("pin and unpin answer with a success response")
    }

    fn pinned_in(response: SuccessResponse) -> bool {
        match response.result {
            ResponseResult::WorkspaceInfo { workspace } => workspace.pinned,
            other => panic!("expected workspace info, got {other:?}"),
        }
    }

    #[test]
    fn workspace_pin_and_unpin_report_and_change_the_pinned_flag() {
        let mut app = app_with_workspaces(&["first", "second"]);

        assert!(pinned_in(pin_call(&mut app, 1, true)));
        assert!(app.state.workspaces[1].pin_order.is_some());
        assert!(app.state.workspaces[0].pin_order.is_none());

        assert!(!pinned_in(pin_call(&mut app, 1, false)));
        assert!(app.state.workspaces[1].pin_order.is_none());
    }

    #[test]
    fn workspace_pin_keeps_pin_order_and_is_idempotent() {
        let mut app = app_with_workspaces(&["first", "second"]);

        pin_call(&mut app, 1, true);
        pin_call(&mut app, 0, true);
        let second_order = app.state.workspaces[1].pin_order.unwrap();
        let first_order = app.state.workspaces[0].pin_order.unwrap();
        assert!(second_order < first_order, "later pins sort after earlier");

        assert!(pinned_in(pin_call(&mut app, 1, true)));
        assert_eq!(app.state.workspaces[1].pin_order, Some(second_order));

        pin_call(&mut app, 1, false);
        assert!(!pinned_in(pin_call(&mut app, 1, false)));
        assert_eq!(
            app.state.workspaces[0].pin_order,
            Some(first_order),
            "unpinning one workspace leaves the other pinned"
        );
    }

    #[test]
    fn workspace_pin_on_an_unknown_id_is_refused_and_changes_nothing() {
        let mut app = app_with_workspaces(&["first", "second"]);
        pin_call(&mut app, 0, true);
        let before: Vec<_> = app.state.workspaces.iter().map(|ws| ws.pin_order).collect();

        for pin in [true, false] {
            let response = app.handle_workspace_pin(
                "req".into(),
                WorkspaceTarget {
                    workspace_id: "w_999".into(),
                },
                pin,
            );
            let error: ErrorResponse = serde_json::from_str(&response).unwrap();
            assert_eq!(error.error.code, "workspace_not_found");
        }

        let after: Vec<_> = app.state.workspaces.iter().map(|ws| ws.pin_order).collect();
        assert_eq!(before, after);
    }

    fn set_appearance(
        app: &mut App,
        workspace_id: &str,
        glyph: Option<&str>,
        color: Option<&str>,
        clear: bool,
    ) -> String {
        app.handle_workspace_set_appearance(
            "req".into(),
            WorkspaceSetAppearanceParams {
                workspace_id: workspace_id.into(),
                glyph: glyph.map(str::to_string),
                color: color.map(str::to_string),
                clear,
            },
        )
    }

    fn appearance_in(response: &str) -> Option<crate::api::schema::WorkspaceAppearanceInfo> {
        let response: SuccessResponse =
            serde_json::from_str(response).expect("set_appearance answers with a success");
        match response.result {
            ResponseResult::WorkspaceInfo { workspace } => workspace.appearance,
            other => panic!("expected workspace info, got {other:?}"),
        }
    }

    fn updated_events(app: &App) -> usize {
        app.event_hub
            .events_after(0)
            .iter()
            .filter(|(_, event)| matches!(event.data, EventData::WorkspaceUpdated { .. }))
            .count()
    }

    fn info(
        glyph: Option<&str>,
        color: Option<&str>,
    ) -> crate::api::schema::WorkspaceAppearanceInfo {
        crate::api::schema::WorkspaceAppearanceInfo {
            glyph: glyph.map(str::to_string),
            color: color.map(str::to_string),
        }
    }

    #[test]
    fn set_appearance_sets_updates_and_clears() {
        let mut app = app_with_workspaces(&["first", "second"]);
        let ws = app.public_workspace_id(1);
        let terminal = "\u{f489}";

        let response = set_appearance(&mut app, &ws, Some(terminal), Some("blue"), false);
        assert_eq!(
            appearance_in(&response),
            Some(info(Some(terminal), Some("blue")))
        );
        assert!(app.state.session_dirty);
        assert_eq!(updated_events(&app), 1);

        let response = set_appearance(&mut app, &ws, None, Some("red"), false);
        assert_eq!(
            appearance_in(&response),
            Some(info(Some(terminal), Some("red")))
        );

        let response = set_appearance(&mut app, &ws, None, Some(""), false);
        assert_eq!(appearance_in(&response), Some(info(Some(terminal), None)));

        let response = set_appearance(&mut app, &ws, None, None, true);
        assert_eq!(appearance_in(&response), None);
        assert_eq!(app.state.workspaces[1].appearance, None);
        assert_eq!(app.state.workspaces[0].appearance, None);
        assert_eq!(updated_events(&app), 4);

        // The same value twice: one event, and the second call leaves the
        // session clean.
        set_appearance(&mut app, &ws, Some("🚀"), Some("Mauve"), false);
        assert_eq!(updated_events(&app), 5);
        app.state.session_dirty = false;
        let response = set_appearance(&mut app, &ws, Some("🚀"), Some("Mauve"), false);
        assert_eq!(
            appearance_in(&response),
            Some(info(Some("🚀"), Some("Mauve")))
        );
        assert_eq!(updated_events(&app), 5);
        assert!(!app.state.session_dirty);

        // workspace.get and workspace.list report it.
        let listed: SuccessResponse =
            serde_json::from_str(&app.handle_workspace_list("list".into())).unwrap();
        let ResponseResult::WorkspaceList { workspaces } = listed.result else {
            panic!("expected a workspace list");
        };
        assert_eq!(workspaces[0].appearance, None);
        assert_eq!(
            workspaces[1].appearance,
            Some(info(Some("🚀"), Some("Mauve")))
        );
    }

    fn look(glyph: Option<&str>, color: Option<&str>) -> crate::workspace::SpaceAppearance {
        crate::workspace::SpaceAppearance {
            glyph: glyph.map(str::to_string),
            color: color.map(str::to_string),
        }
    }

    #[test]
    fn a_hand_made_look_wins_over_the_repo_file() {
        let mut app = app_with_workspaces(&["first"]);
        let ws = app.public_workspace_id(0);
        app.state.workspaces[0].repo_settings.appearance = Some(look(Some("🚀"), Some("peach")));

        // One part changed by hand keeps the other one shown.
        let response = set_appearance(&mut app, &ws, None, Some("red"), false);
        assert_eq!(
            appearance_in(&response),
            Some(info(Some("🚀"), Some("red")))
        );
        let response = set_appearance(&mut app, &ws, None, None, true);
        assert_eq!(
            appearance_in(&response),
            Some(info(Some("🚀"), Some("peach")))
        );
        // The repo's own look is no choice: the space follows the file.
        set_appearance(&mut app, &ws, Some("🚀"), Some("peach"), false);
        assert_eq!(app.state.workspaces[0].appearance, None);
    }

    #[test]
    fn save_appearance_writes_the_repo_file_and_follows_it() {
        let repo = std::env::temp_dir().join(format!("herdr-save-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(repo.join(".git/objects")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let mut app = app_with_workspaces(&["first"]);
        let ws = app.public_workspace_id(0);
        let move_to = |app: &mut App, cwd: &std::path::Path| {
            app.state.workspaces[0].identity_cwd = cwd.to_path_buf();
            for terminal in app.state.terminals.values_mut() {
                terminal.cwd = cwd.to_path_buf();
            }
        };
        let save = |app: &mut App, color: Option<&str>| {
            app.handle_workspace_save_appearance(
                "req".into(),
                WorkspaceSaveAppearanceParams {
                    workspace_id: ws.clone(),
                    glyph: None,
                    color: color.map(str::to_string),
                },
            )
        };
        let code = |response: &str| {
            let error: ErrorResponse = serde_json::from_str(response).unwrap();
            error.error.code
        };

        move_to(&mut app, &repo);
        assert_eq!(code(&save(&mut app, None)), "nothing_to_save");
        assert_eq!(
            code(&save(&mut app, Some("vivid-plum"))),
            "invalid_appearance"
        );
        assert!(!repo.join(".herdr").exists());

        app.state.workspaces[0].set_appearance(Some(look(Some("🚀"), Some("peach"))));
        let response = save(&mut app, Some("red"));
        assert_eq!(
            appearance_in(&response),
            Some(info(Some("🚀"), Some("red")))
        );
        assert_eq!(app.state.workspaces[0].appearance, None);
        let settings = crate::workspace::repo_settings::read(&repo);
        assert_eq!(settings.name.as_deref(), Some("first"));
        assert_eq!(settings.appearance, Some(look(Some("🚀"), Some("red"))));
        std::fs::remove_dir_all(&repo).unwrap();

        std::fs::create_dir_all(&repo).unwrap();
        assert_eq!(code(&save(&mut app, None)), "not_a_git_repository");
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn set_appearance_rejects_invalid_values_and_unknown_workspace() {
        let mut app = app_with_workspaces(&["first", "second"]);
        let ws = app.public_workspace_id(0);
        set_appearance(&mut app, &ws, Some("🚀"), Some("peach"), false);
        app.state.session_dirty = false;
        let events = updated_events(&app);
        let before = app.state.workspaces[0].appearance.clone();

        for (glyph, color, field) in [
            (Some("ab"), Some("blue"), "glyph"),
            (Some("\u{f489}"), Some("purple"), "color"),
            (None, Some("#12345"), "color"),
        ] {
            let response = set_appearance(&mut app, &ws, glyph, color, false);
            let error: ErrorResponse = serde_json::from_str(&response).unwrap();
            assert_eq!(error.error.code, "invalid_appearance");
            assert!(
                error.error.message.starts_with(field),
                "{}",
                error.error.message
            );
        }
        let response = set_appearance(&mut app, "w_999", Some("🚀"), None, false);
        let error: ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "workspace_not_found");

        assert_eq!(app.state.workspaces[0].appearance, before);
        assert_eq!(app.state.workspaces[1].appearance, None);
        assert!(!app.state.session_dirty);
        assert_eq!(updated_events(&app), events);
    }

    // `new_cwd = follow` must anchor on the focused pane for every creation
    // surface. Splits and tabs already do; a new workspace must follow the
    // focused pane too, not the source workspace's first-tab root pane.
    #[tokio::test]
    async fn workspace_create_follows_focused_pane_cwd_not_first_tab_root() {
        use super::super::test_support::{exiting_test_command, shutdown_test_runtimes};
        use crate::config::ShellModeConfig;

        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.default_shell = exiting_test_command().into();
        app.state.shell_mode = ShellModeConfig::NonLogin;
        app.state.workspaces = vec![Workspace::test_new("spaces")];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.ensure_test_terminals();

        // Second tab becomes the focused pane, away from tab 1's root pane.
        let response = app.handle_tab_create(
            "tab".into(),
            crate::api::schema::TabCreateParams {
                workspace_id: None,
                cwd: None,
                focus: true,
                label: None,
                env: Default::default(),
                on: None,
            },
        );
        let _: SuccessResponse = serde_json::from_str(&response).unwrap();
        // Drop runtimes so cwd resolution deterministically uses cached state.
        shutdown_test_runtimes(&mut app);

        let focused_cwd = std::env::temp_dir().join(format!(
            "herdr-ws-follow-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&focused_cwd).unwrap();
        let ws = &app.state.workspaces[0];
        let root_cwd = ws.identity_cwd.clone();
        let focused_pane = ws.focused_pane_id().unwrap();
        assert_ne!(focused_pane, ws.tabs[0].root_pane);
        let terminal_id = ws.terminal_id(focused_pane).cloned().unwrap();
        app.state.terminals.get_mut(&terminal_id).unwrap().cwd = focused_cwd.clone();

        let response = app.handle_workspace_create(
            "req".into(),
            WorkspaceCreateParams {
                source_workspace_id: None,
                cwd: None,
                focus: false,
                label: None,
                env: Default::default(),
                on: None,
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert!(matches!(
            success.result,
            ResponseResult::WorkspaceCreated { .. }
        ));
        let created_cwd = &app.state.workspaces[1].identity_cwd;
        assert_eq!(
            crate::worktree::canonical_or_original(created_cwd),
            crate::worktree::canonical_or_original(&focused_cwd)
        );
        assert_ne!(
            crate::worktree::canonical_or_original(created_cwd),
            crate::worktree::canonical_or_original(&root_cwd)
        );
        shutdown_test_runtimes(&mut app);
        let _ = std::fs::remove_dir_all(&focused_cwd);
    }

    #[tokio::test]
    async fn workspace_create_uses_explicit_source_workspace() {
        use super::super::test_support::{exiting_test_command, shutdown_test_runtimes};
        use crate::config::ShellModeConfig;

        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.default_shell = exiting_test_command().into();
        app.state.shell_mode = ShellModeConfig::NonLogin;
        app.state.workspaces = vec![Workspace::test_new("first"), Workspace::test_new("source")];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.ensure_test_terminals();
        shutdown_test_runtimes(&mut app);

        let source_cwd =
            std::env::temp_dir().join(format!("herdr-ws-explicit-source-{}", std::process::id()));
        std::fs::create_dir_all(&source_cwd).unwrap();
        let pane_id = app.state.workspaces[1].focused_pane_id().unwrap();
        let terminal_id = app.state.workspaces[1]
            .terminal_id(pane_id)
            .cloned()
            .unwrap();
        app.state.terminals.get_mut(&terminal_id).unwrap().cwd = source_cwd.clone();
        let source_workspace_id = app.public_workspace_id(1);

        let response = app.handle_workspace_create(
            "req".into(),
            WorkspaceCreateParams {
                source_workspace_id: Some(source_workspace_id),
                cwd: None,
                focus: false,
                label: None,
                env: Default::default(),
                on: None,
            },
        );
        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert!(matches!(
            success.result,
            ResponseResult::WorkspaceCreated { .. }
        ));
        assert_eq!(
            crate::worktree::canonical_or_original(&app.state.workspaces[2].identity_cwd),
            crate::worktree::canonical_or_original(&source_cwd)
        );

        let invalid = app.handle_workspace_create(
            "invalid".into(),
            WorkspaceCreateParams {
                source_workspace_id: Some("w_999".into()),
                cwd: None,
                focus: false,
                label: None,
                env: Default::default(),
                on: None,
            },
        );
        let error: ErrorResponse = serde_json::from_str(&invalid).unwrap();
        assert_eq!(error.error.code, "workspace_not_found");

        let captured = app.handle_workspace_create(
            "captured".into(),
            WorkspaceCreateParams {
                source_workspace_id: Some("w_999".into()),
                cwd: Some(source_cwd.display().to_string()),
                focus: false,
                label: None,
                env: Default::default(),
                on: None,
            },
        );
        let success: SuccessResponse = serde_json::from_str(&captured).unwrap();
        assert!(matches!(
            success.result,
            ResponseResult::WorkspaceCreated { .. }
        ));
        assert_eq!(
            crate::worktree::canonical_or_original(&app.state.workspaces[3].identity_cwd),
            crate::worktree::canonical_or_original(&source_cwd)
        );
        shutdown_test_runtimes(&mut app);
        let _ = std::fs::remove_dir_all(&source_cwd);
    }

    fn app_with_linked_worktree() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![Workspace::test_new("issue")];
        app.state.workspaces[0].worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "repo-key".into(),
            label: "herdr".into(),
            repo_root: "/repo/herdr".into(),
            checkout_path: "/repo/herdr-issue".into(),
            is_linked_worktree: true,
        });
        app
    }

    fn app_with_worktree_group() -> App {
        let mut app = app_with_linked_worktree();
        let mut parent = Workspace::test_new("parent");
        parent.worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "repo-key".into(),
            label: "herdr".into(),
            repo_root: "/repo/herdr".into(),
            checkout_path: "/repo/herdr".into(),
            is_linked_worktree: false,
        });
        app.state.workspaces.insert(0, parent);
        app.state.active = Some(1);
        app.state.selected = 1;
        app.state.mode = crate::app::Mode::Terminal;
        app
    }

    #[test]
    fn restored_group_close_waits_for_every_membership_before_mutating_state() {
        for method in ["workspace.close", "pane.close", "tab.close", "group"] {
            for pending_index in [0, 2] {
                for valid in [false, true] {
                    let mut app = app_with_worktree_group();
                    let parent = app.state.workspaces.remove(0);
                    let linked = app.state.workspaces.remove(0);
                    app.state = crate::app::AppState::test_with_adversarial_identity_state();
                    app.state.workspaces.insert(0, parent);
                    app.state.workspaces.push(linked);
                    app.state.confirm_close = false;
                    app.state.ensure_test_terminals();
                    app.state.assert_invariants_for_test();
                    let expected = app.state.workspaces[pending_index]
                        .worktree_space
                        .clone()
                        .unwrap();
                    let pending_id = app.state.workspaces[pending_index].id.clone();
                    app.pending_restored_worktree_spaces
                        .push((pending_id.clone(), expected.clone()));
                    let parent_pane = app.state.workspaces[0].tabs[0].root_pane;
                    let request = serde_json::json!({
                        "id": "req",
                        "method": if method == "group" { "workspace.close" } else { method },
                        "params": match method {
                            "pane.close" => serde_json::json!({"pane_id": app.public_pane_id(0, parent_pane).unwrap()}),
                            "tab.close" => serde_json::json!({"tab_id": app.public_tab_id(0, 0).unwrap()}),
                            _ => serde_json::json!({"workspace_id": app.public_workspace_id(0), "close_group": method == "group"}),
                        }
                    });
                    let before = app.workspace_list_info();
                    let response =
                        app.handle_api_request(serde_json::from_value(request.clone()).unwrap());
                    let response: ErrorResponse = serde_json::from_str(&response).unwrap();
                    assert_eq!(response.error.code, "worktree_operation_in_progress");
                    assert_eq!(app.workspace_list_info(), before);
                    assert!(app.state.terminal_runtime_shutdowns.is_empty());
                    assert!(app.event_hub.events_after(0).is_empty());
                    app.state.assert_invariants_for_test();

                    app.handle_internal_event(
                        crate::events::AppEvent::RestoredWorktreeSpaceChecked {
                            workspace_id: pending_id,
                            expected,
                            valid,
                        },
                    );
                    let response = app.handle_api_request(serde_json::from_value(request).unwrap());
                    if valid && method == "workspace.close" {
                        let response: ErrorResponse = serde_json::from_str(&response).unwrap();
                        assert_eq!(response.error.code, "workspace_group_close_required");
                    } else {
                        let _: SuccessResponse = serde_json::from_str(&response).unwrap();
                        assert_eq!(app.state.workspaces.len(), if valid { 1 } else { 2 });
                    }
                    app.state.assert_invariants_for_test();
                }
            }
        }
    }

    #[test]
    fn restored_linked_workspace_can_close_while_its_validation_is_pending() {
        let mut app = app_with_worktree_group();
        let linked = &app.state.workspaces[1];
        app.pending_restored_worktree_spaces
            .push((linked.id.clone(), linked.worktree_space.clone().unwrap()));
        let response = app.handle_workspace_close(
            "req".into(),
            WorkspaceCloseParams {
                workspace_id: app.public_workspace_id(1),
                close_group: true,
                force: false,
            },
        );
        let _: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(app.state.workspaces.len(), 1);
        assert_eq!(app.state.workspaces[0].display_name(), "parent");
    }

    #[test]
    fn api_workspace_close_parent_group_requires_explicit_group_intent() {
        for confirm_close in [true, false] {
            let mut app = app_with_worktree_group();
            app.state.confirm_close = confirm_close;
            let parent_id = app.public_workspace_id(0);
            let workspace_ids = app
                .state
                .workspaces
                .iter()
                .map(|workspace| workspace.id.clone())
                .collect::<Vec<_>>();

            let request: crate::api::schema::Request = serde_json::from_value(serde_json::json!({
                "id": "req",
                "method": "workspace.close",
                "params": { "workspace_id": parent_id }
            }))
            .unwrap();
            let response = app.handle_api_request(request);

            let response: serde_json::Value = serde_json::from_str(&response).unwrap();
            assert_eq!(response["error"]["code"], "workspace_group_close_required");
            assert!(app.event_hub.events_after(0).is_empty());
            assert_eq!(app.state.mode, crate::app::Mode::Terminal);
            assert_eq!(app.state.active, Some(1));
            assert_eq!(app.state.selected, 1);
            assert_eq!(
                app.state
                    .workspaces
                    .iter()
                    .map(|workspace| workspace.id.clone())
                    .collect::<Vec<_>>(),
                workspace_ids
            );
        }
    }

    #[test]
    fn duplicate_repo_parents_close_independently_unless_group_is_explicit() {
        for method in ["workspace.close", "pane.close", "tab.close", "group"] {
            for target_index in [1, 3] {
                let mut app = app_with_worktree_group();
                let parent = app.state.workspaces.remove(0);
                let linked = app.state.workspaces.remove(0);
                let mut duplicate = Workspace::test_new("duplicate");
                duplicate.worktree_space = parent.worktree_space.clone();
                app.state = crate::app::state::AppState::test_with_adversarial_identity_state();
                let focused_id = app.state.workspaces[0].id.clone();
                app.state.workspaces.extend([parent, linked, duplicate]);
                app.state.ensure_test_terminals();
                app.state.assert_invariants_for_test();
                let target_id = app.public_workspace_id(target_index);
                let target_pane = app.state.workspaces[target_index].tabs[0].root_pane;
                let target_terminal = app
                    .state
                    .terminal_id_for_pane(target_index, target_pane)
                    .unwrap();
                let closed_indices = if method == "group" {
                    vec![1, 2, 3]
                } else {
                    vec![target_index]
                };
                let closed_ids = closed_indices
                    .iter()
                    .map(|index| app.public_workspace_id(*index))
                    .collect::<Vec<_>>();
                let surviving_ids = app
                    .state
                    .workspaces
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| !closed_indices.contains(index))
                    .map(|(_, workspace)| workspace.id.clone())
                    .collect::<Vec<_>>();
                let request = serde_json::json!({
                    "id": "req",
                    "method": if method == "group" { "workspace.close" } else { method },
                    "params": match method {
                        "pane.close" => serde_json::json!({"pane_id": app.public_pane_id(target_index, target_pane).unwrap()}),
                        "tab.close" => serde_json::json!({"tab_id": app.public_tab_id(target_index, 0).unwrap()}),
                        _ => serde_json::json!({"workspace_id": target_id, "close_group": method == "group"}),
                    }
                });

                let response = app.handle_api_request(serde_json::from_value(request).unwrap());
                let _: SuccessResponse = serde_json::from_str(&response).unwrap();

                assert_eq!(
                    app.state
                        .workspaces
                        .iter()
                        .map(|workspace| workspace.id.clone())
                        .collect::<Vec<_>>(),
                    surviving_ids
                );
                assert_eq!(
                    app.state.workspaces[app.state.active.unwrap()].id,
                    focused_id
                );
                assert!(!app.state.terminals.contains_key(&target_terminal));
                app.state.assert_invariants_for_test();
                let closed_events = app
                    .event_hub
                    .events_after(0)
                    .into_iter()
                    .filter_map(|(_, event)| match event.data {
                        EventData::WorkspaceClosed { workspace_id, .. } => Some(workspace_id),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(closed_events, closed_ids);
            }
        }
    }

    #[test]
    fn api_workspace_close_noncontiguous_group_preserves_adversarial_identity_state() {
        let mut app = app_with_worktree_group();
        let parent = app.state.workspaces.remove(0);
        let linked = app.state.workspaces.remove(0);
        app.state = crate::app::state::AppState::test_with_adversarial_identity_state();
        let survivor_id = app.state.workspaces[0].id.clone();
        app.state.workspaces.insert(0, parent);
        app.state.workspaces.push(linked);
        app.state.active = Some(1);
        app.state.selected = 1;
        app.state.mode = crate::app::Mode::Terminal;
        app.state.ensure_test_terminals();
        let closed_pane_ids = [0, 2].map(|index| app.state.workspaces[index].tabs[0].root_pane);
        let closed_terminal_ids = [0, 2].map(|index| {
            app.state
                .terminal_id_for_pane(index, app.state.workspaces[index].tabs[0].root_pane)
                .expect("closed workspace pane has a terminal")
        });
        for pane_id in closed_pane_ids {
            app.state.plugin_panes.insert(
                pane_id,
                crate::app::state::PluginPaneRecord {
                    plugin_id: "example.pane".into(),
                    entrypoint: "board".into(),
                },
            );
        }
        app.state.assert_invariants_for_test();

        let parent_id = app.public_workspace_id(0);
        let closed = [0, 2]
            .into_iter()
            .map(|index| (app.public_workspace_id(index), app.workspace_info(index)))
            .collect::<Vec<_>>();

        let response = app.handle_workspace_close(
            "req".into(),
            WorkspaceCloseParams {
                workspace_id: parent_id,
                close_group: true,
                force: false,
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(success.id, "req");
        assert_eq!(app.state.workspaces.len(), 1);
        assert_eq!(app.state.workspaces[0].id, survivor_id);
        for terminal_id in closed_terminal_ids {
            assert!(!app.state.terminals.contains_key(&terminal_id));
        }
        for pane_id in closed_pane_ids {
            assert!(!app.state.plugin_panes.contains_key(&pane_id));
        }
        assert!(app.state.terminal_runtime_shutdowns.is_empty());
        app.state.assert_invariants_for_test();
        let events = app.event_hub.events_after(0);
        assert_eq!(events.len(), closed.len());
        for ((_, event), (workspace_id, workspace)) in events.iter().zip(closed) {
            assert!(matches!(event.event, EventKind::WorkspaceClosed));
            assert!(matches!(
                &event.data,
                EventData::WorkspaceClosed {
                    workspace_id: closed_id,
                    workspace: Some(closed_workspace),
                } if closed_id == &workspace_id && closed_workspace == &workspace
            ));
        }
    }

    #[test]
    fn api_workspace_close_closes_linked_worktree_workspace_only() {
        let mut app = app_with_worktree_group();
        let linked_id = app.public_workspace_id(1);

        let response = app.handle_workspace_close(
            "req".into(),
            WorkspaceCloseParams {
                workspace_id: linked_id,
                close_group: true,
                force: false,
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(success.id, "req");
        assert_eq!(app.state.workspaces.len(), 1);
        assert_eq!(app.state.workspaces[0].display_name(), "parent");
    }

    #[test]
    fn api_workspace_close_event_includes_final_worktree_snapshot() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            event_hub.clone(),
        );
        app.state.workspaces = app_with_linked_worktree().state.workspaces;
        let workspace_id = app.state.workspaces[0].id.clone();

        let response = app.handle_workspace_close(
            "req".into(),
            WorkspaceCloseParams {
                workspace_id: workspace_id.clone(),
                close_group: false,
                force: false,
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(success.id, "req");
        let events = event_hub.events_after(0);
        assert!(events.iter().any(|(_, event)| {
            matches!(
                &event.data,
                EventData::WorkspaceClosed {
                    workspace_id: closed_id,
                    workspace: Some(workspace),
                } if closed_id == &workspace_id
                    && workspace
                        .worktree
                        .as_ref()
                        .is_some_and(|worktree| worktree.is_linked_worktree)
            )
        }));
    }

    #[test]
    fn workspace_metadata_tokens_patch_clear_and_emit_snapshot() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            event_hub.clone(),
        );
        app.state.workspaces = vec![Workspace::test_new("one")];
        let workspace_id = app.public_workspace_id(0);

        for (tokens, expected) in [
            (
                std::collections::HashMap::from([
                    ("summary".into(), Some("reviewing auth".into())),
                    ("jj_status".into(), Some("2 changes".into())),
                ]),
                std::collections::HashMap::from([
                    ("summary".into(), "reviewing auth".into()),
                    ("jj_status".into(), "2 changes".into()),
                ]),
            ),
            (
                std::collections::HashMap::from([
                    ("summary".into(), Some("done".into())),
                    ("jj_status".into(), None),
                ]),
                std::collections::HashMap::from([("summary".into(), "done".into())]),
            ),
        ] {
            let response = app.handle_api_request(crate::api::schema::Request {
                id: "req".into(),
                method: crate::api::schema::Method::WorkspaceReportMetadata(
                    WorkspaceReportMetadataParams {
                        workspace_id: workspace_id.clone(),
                        source: "user:test".into(),
                        tokens,
                        seq: None,
                        ttl_ms: None,
                    },
                ),
            });
            let success: SuccessResponse = serde_json::from_str(&response).unwrap();
            assert_eq!(success.result, ResponseResult::Ok {});
            assert_eq!(app.workspace_info(0).tokens, expected);
        }

        assert!(event_hub.events_after(0).iter().any(|(_, event)| matches!(
            &event.data,
            EventData::WorkspaceMetadataUpdated { workspace }
                if workspace.tokens.get("summary").map(String::as_str) == Some("done")
                    && !workspace.tokens.contains_key("jj_status")
        )));
    }

    #[test]
    fn workspace_token_ttl_expires_through_runtime_and_emits_update() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            event_hub.clone(),
        );
        app.state.workspaces = vec![Workspace::test_new("one")];
        let workspace_id = app.public_workspace_id(0);
        let response = app.handle_workspace_report_metadata(
            "req".into(),
            WorkspaceReportMetadataParams {
                workspace_id,
                source: "user:test".into(),
                tokens: std::collections::HashMap::from([(
                    "summary".into(),
                    Some("temporary".into()),
                )]),
                seq: None,
                ttl_ms: Some(1),
            },
        );
        let _: SuccessResponse = serde_json::from_str(&response).unwrap();
        let deadline = app.agent_metadata_deadline.expect("token deadline");

        app.expire_metadata_at(deadline, deadline);

        assert!(app.workspace_info(0).tokens.is_empty());
        assert!(event_hub.events_after(0).iter().any(|(_, event)| matches!(
            &event.data,
            EventData::WorkspaceMetadataUpdated { workspace } if workspace.tokens.is_empty()
        )));
    }

    #[test]
    fn api_workspace_move_reorders_workspaces() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            event_hub.clone(),
        );
        app.state.workspaces = vec![
            Workspace::test_new("one"),
            Workspace::test_new("two"),
            Workspace::test_new("three"),
        ];
        app.state.active = Some(0);
        app.state.selected = 0;
        let moved_id = app.public_workspace_id(0);

        let response = app.handle_workspace_move(
            "req".into(),
            WorkspaceMoveParams {
                workspace_id: moved_id.clone(),
                insert_index: 3,
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::WorkspaceList { workspaces } = success.result else {
            panic!("expected workspace list");
        };
        assert_eq!(workspaces[2].workspace_id, moved_id);
        assert_eq!(app.state.workspaces[2].display_name(), "one");
        let events = event_hub.events_after(0);
        assert!(events.iter().any(|(_, event)| {
            matches!(
                &event.data,
                EventData::WorkspaceMoved {
                    workspace_id,
                    insert_index: 3,
                    workspaces,
                } if workspace_id == &moved_id
                    && workspaces[2].workspace_id == moved_id
            )
        }));
    }

    #[test]
    fn api_workspace_move_block_reorders_atomically() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            event_hub.clone(),
        );
        app.state.workspaces = vec![
            Workspace::test_new("child"),
            Workspace::test_new("normal"),
            Workspace::test_new("parent"),
            Workspace::test_new("tail"),
        ];
        let parent_id = app.public_workspace_id(2);
        let child_id = app.public_workspace_id(0);
        let tail_id = app.public_workspace_id(3);

        let response = app.handle_workspace_move_block(
            "req".into(),
            WorkspaceMoveBlockParams {
                workspace_ids: vec![parent_id.clone(), child_id.clone()],
                before_workspace_id: Some(tail_id.clone()),
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::WorkspaceList { workspaces } = success.result else {
            panic!("expected workspace list");
        };
        assert_eq!(
            app.state
                .workspaces
                .iter()
                .map(|workspace| workspace.display_name())
                .collect::<Vec<_>>(),
            ["normal", "parent", "child", "tail"]
        );
        assert_eq!(workspaces[1].workspace_id, parent_id);
        assert_eq!(workspaces[2].workspace_id, child_id);
        let events = event_hub.events_after(0);
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0].1.data,
            EventData::WorkspaceReordered {
                workspace_ids,
                before_workspace_id,
                workspaces,
            } if workspace_ids.first() == Some(&parent_id)
                && workspace_ids.get(1) == Some(&child_id)
                && workspace_ids.len() == 2
                && before_workspace_id.as_deref() == Some(tail_id.as_str())
                && workspaces[1].workspace_id == parent_id
        ));
    }

    #[test]
    fn api_workspace_move_noop_does_not_emit_event() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            event_hub.clone(),
        );
        app.state.workspaces = vec![Workspace::test_new("one"), Workspace::test_new("two")];
        let moved_id = app.public_workspace_id(0);

        let response = app.handle_workspace_move(
            "req".into(),
            WorkspaceMoveParams {
                workspace_id: moved_id.clone(),
                insert_index: 1,
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::WorkspaceList { workspaces } = success.result else {
            panic!("expected workspace list");
        };
        assert_eq!(workspaces[0].workspace_id, moved_id);
        assert!(event_hub.events_after(0).is_empty());
    }
}
