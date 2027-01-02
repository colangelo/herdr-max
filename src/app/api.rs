use std::time::{Duration, Instant};

mod agent_view;
mod agents;
mod application_scroll;
mod env;
mod guarded_panes;
#[cfg(all(test, unix))]
pub(crate) use guarded_panes::test_app_on_fake_core;
mod integrations;
mod layouts;
mod orphan_panes;
mod panes;
pub(crate) use panes::move_response;
pub(crate) mod plugins;
pub(super) mod responses;
mod session;
mod sync_pair;
mod tabs;
mod tasks;
pub(crate) use tasks::TodoMigration;
mod todos;
mod work;
mod workspaces;
mod worktrees;

use super::{api_helpers::pane_agent_status, App, Mode, OverlayPaneState, ToastKind};
use crate::events::AppEvent;

const API_NOTIFICATION_RATE_LIMIT: Duration = Duration::from_secs(1);
#[cfg(windows)]
const WINDOWS_POWERSHELL_AGENT_EXIT_RESPAWN_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeExitAction {
    RespawnShell,
    ClosePane,
}

/// What a respawn should start in the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RespawnTarget {
    /// Re-run the pane's recorded launch argv, falling back to the shell when
    /// the pane has none. What a user-requested respawn asks for.
    LaunchArgv,
    /// Always a fresh shell. What the agent-exit path asks for, so a launch
    /// command that exited on its own leaves a usable shell behind.
    Shell,
}

/// The pane that keeps an agent session another pane would resume
/// (fork issue 426).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentSessionHolder {
    pub(crate) public_pane_id: String,
    /// It is suspended rather than running the agent.
    pub(crate) suspended: bool,
}

impl App {
    pub(crate) fn handle_internal_event_with_render_impact(&mut self, ev: AppEvent) -> bool {
        match ev {
            AppEvent::GitStatusRefreshed {
                results,
                cache_updates,
            } => self.handle_git_status_refreshed(results, cache_updates),
            AppEvent::AgentRepositoriesFound { found } => self.take_agent_repositories(found),
            AppEvent::TabBarCommandFinished {
                generation,
                segment_index,
                result,
            } => self.handle_tab_bar_command_finished(generation, segment_index, result),
            AppEvent::WorktreeReadFinished(result) => {
                let changes_workspace = matches!(
                    &result.request.method,
                    crate::api::schema::Method::WorktreeOpen(_)
                );
                self.handle_api_worktree_read_finished(*result);
                changes_workspace
            }
            AppEvent::TaskStore { generation, event } => {
                if generation == self.tasks.generation() {
                    let changed = self.tasks.apply(event);
                    self.publish_task_changes(changed);
                    // The next deadline only moves when a run record came in.
                    if self.tasks.take_runs_changed() {
                        self.arm_task_status_timer();
                    }
                }
                false
            }
            AppEvent::TaskStatusDue { generation } => {
                if generation == self.tasks.generation() {
                    self.task_status_timer_fired();
                }
                false
            }
            ev @ AppEvent::TerminalBell { .. } => {
                self.handle_internal_event(ev);
                false
            }
            ev => {
                self.handle_internal_event(ev);
                true
            }
        }
    }

    fn handle_git_status_refreshed(
        &mut self,
        results: Vec<crate::workspace::WorkspaceGitStatus>,
        cache_updates: Vec<(std::path::PathBuf, crate::workspace::GitStatusCacheEntry)>,
    ) -> bool {
        self.git_refresh_in_flight = false;
        for (key, entry) in cache_updates {
            self.git_status_cache.insert(key, entry);
        }
        if self.git_refresh_due_after_in_flight {
            self.mark_git_status_refresh_due(Instant::now());
            self.git_refresh_due_after_in_flight = false;
        } else {
            self.last_git_remote_status_refresh = Instant::now();
        }
        let changed = self
            .state
            .apply_workspace_git_statuses(&self.terminal_runtimes, results);
        if changed {
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
        changed
    }

    pub(crate) fn handle_internal_event(&mut self, ev: AppEvent) {
        let _ = self.handle_internal_event_with_pane_updates(ev);
    }

    pub(crate) fn handle_internal_event_with_pane_updates(
        &mut self,
        ev: AppEvent,
    ) -> Vec<crate::app::actions::PaneStateUpdate> {
        let mut worktree_restore_failed = false;
        let ev = match ev {
            AppEvent::WorktreeRuntimeRestoreFailed {
                pane_id,
                operation_id,
            } => {
                if !self.claim_worktree_runtime_restore_failure(pane_id, operation_id) {
                    return Vec::new();
                }
                worktree_restore_failed = true;
                AppEvent::PaneDied {
                    pane_id,
                    exit_reason: crate::platform::ChildExitReason::Exited,
                }
            }
            AppEvent::CoreProgramUnended(program) => {
                self.report_unended_core_program(Some(program));
                return Vec::new();
            }
            AppEvent::AgentCanStart { terminal_id } => {
                self.agent_can_start(&terminal_id);
                return Vec::new();
            }
            ev => ev,
        };
        if matches!(
            &ev,
            AppEvent::TerminalBell { .. } | AppEvent::ClipboardWrite { .. }
        ) {
            return Vec::new();
        }

        #[cfg(unix)]
        if let AppEvent::CoreSessionsAnswered { sessions } = ev {
            self.attach_waiting_panes(&sessions, std::time::Instant::now());
            return Vec::new();
        }

        #[cfg(unix)]
        if let AppEvent::CoreOrphanFound(found) = ev {
            self.handle_core_orphan_found(*found);
            return Vec::new();
        }

        #[cfg(unix)]
        if let AppEvent::View(event) = ev {
            self.handle_view_event(event);
            return Vec::new();
        }

        #[cfg(unix)]
        if let AppEvent::CoreMachines { probes } = ev {
            self.handle_core_machines(&probes, std::time::Instant::now());
            return Vec::new();
        }

        if let AppEvent::IdleMoveStopped { pane_id, serial } = ev {
            self.idle_move_stopped(pane_id, serial);
            return Vec::new();
        }

        if let AppEvent::PaneResumed {
            pane_id,
            terminal_id,
            outcome,
        } = ev
        {
            self.install_resumed_pane(pane_id, terminal_id, outcome, std::time::Instant::now());
            return Vec::new();
        }

        #[cfg(unix)]
        if let AppEvent::CoreViewer(fact) = ev {
            self.handle_core_viewer(fact);
            return Vec::new();
        }

        #[cfg(unix)]
        if let AppEvent::CoreLabels(fact) = ev {
            self.handle_core_labels(fact);
            return Vec::new();
        }

        #[cfg(unix)]
        if matches!(ev, AppEvent::CoreGaveUp) {
            self.core_gave_up();
            return Vec::new();
        }

        if let AppEvent::CoreUnreachable { since: Some(_), .. } = &ev {
            self.pane_suspensions.count_notice(
                super::pane_suspension::CoreNotice::Unreachable,
                std::time::Instant::now(),
            );
        }

        if let AppEvent::GitStatusRefreshed {
            results,
            cache_updates,
        } = ev
        {
            self.handle_git_status_refreshed(results, cache_updates);
            return Vec::new();
        }

        if let AppEvent::RestoredWorktreeSpaceChecked {
            workspace_id,
            expected,
            valid,
        } = ev
        {
            self.pending_restored_worktree_spaces
                .retain(|(id, space)| id != &workspace_id || space != &expected);
            let changed_workspace = (!valid)
                .then(|| {
                    self.state.workspaces.iter().position(|workspace| {
                        workspace.id == workspace_id
                            && workspace.worktree_space.as_ref() == Some(&expected)
                    })
                })
                .flatten();
            self.state
                .handle_app_event(AppEvent::RestoredWorktreeSpaceChecked {
                    workspace_id,
                    expected,
                    valid,
                });
            if let Some(ws_idx) = changed_workspace {
                self.emit_workspace_updated(ws_idx);
            }
            return Vec::new();
        }

        if let AppEvent::TabBarCommandFinished {
            generation,
            segment_index,
            result,
        } = ev
        {
            let _ = self.handle_tab_bar_command_finished(generation, segment_index, result);
            return Vec::new();
        }

        if let AppEvent::PluginCommandFinished {
            log_id,
            finished_unix_ms,
            exit_code,
            stdout,
            stderr,
            error,
        } = ev
        {
            self.state.plugin_commands_in_flight =
                self.state.plugin_commands_in_flight.saturating_sub(1);
            if let Some(log) = self
                .state
                .plugin_command_logs
                .iter_mut()
                .find(|log| log.log_id == log_id)
            {
                log.finished_unix_ms = Some(finished_unix_ms);
                log.exit_code = exit_code;
                log.stdout = Some(stdout);
                log.stderr = Some(stderr);
                log.error = error;
                log.status = if log.error.is_none() && log.exit_code == Some(0) {
                    crate::api::schema::PluginCommandStatus::Succeeded
                } else {
                    crate::api::schema::PluginCommandStatus::Failed
                };
            }
            return Vec::new();
        }

        if let AppEvent::WorktreeReadFinished(result) = ev {
            self.handle_api_worktree_read_finished(*result);
            return Vec::new();
        }

        if let AppEvent::WorktreeAddFinished(result) = ev {
            self.handle_api_worktree_add_finished(*result);
            return Vec::new();
        }

        if let AppEvent::WorktreeRemoveFinished(result) = ev {
            return self.handle_api_worktree_remove_finished(*result);
        }

        if let AppEvent::ReportedAgentShellReturned {
            pane_id,
            observed_at,
        } = &ev
        {
            if self
                .find_pane(*pane_id)
                .and_then(|(_, pane)| self.terminal_runtimes.get(&pane.attached_terminal_id))
                .is_some_and(|runtime| !runtime.accept_reported_shell_return(*observed_at))
            {
                return Vec::new();
            }
        }

        // A view's pane whose far address holds another program now is
        // bound to it afresh, not ended (security review M3).
        #[cfg(unix)]
        if let AppEvent::PaneDied { pane_id, .. } = &ev {
            if self.rebind_replaced_view_pane(*pane_id) {
                return Vec::new();
            }
        }

        let mut worktree_restore_updates = Vec::new();
        if let AppEvent::PaneDied {
            pane_id,
            exit_reason,
        } = &ev
        {
            // The exit of a runtime a respawn or a move deliberately replaced.
            // The pane runs its replacement, or waits to start one, so this
            // reports nothing about the pane's current process. The mark is
            // spent either way: on this exit, or as one its runtime never sent.
            // While a move stops its agent the pane's runtime still lives
            // and its exit says nothing about the pane (fork issue 302). A
            // worktree restore's failure is its own report, not the runtime's.
            if !worktree_restore_failed && self.idle_moves.contains_key(pane_id) {
                return Vec::new();
            }
            let replaced = self.exit_is_of_a_replaced_runtime(*pane_id);
            self.respawn_replaced_runtimes.remove(pane_id);
            if replaced {
                return Vec::new();
            }
            // The second end a moved core terminal reports (fork issue 301).
            if self.moved_second_exit.remove(pane_id) && self.exit_is_unreported(*pane_id) {
                return Vec::new();
            }
            if self.popup_program_ended(*pane_id) {
                return Vec::new();
            }
            if let Some(cause) = exit_reason.suspend_cause() {
                if self.suspend_pane_after_exit(*pane_id, cause) {
                    return Vec::new();
                }
            }
            if worktree_restore_failed {
                worktree_restore_updates
                    .extend(self.publish_worktree_runtime_agent_release(*pane_id));
            } else {
                let expected_exit = self
                    .pending_worktree_remove_runtime_exits
                    .get_mut(pane_id)
                    .map(|remaining| {
                        *remaining -= 1;
                        *remaining == 0
                    });
                if let Some(remove_entry) = expected_exit {
                    let restore_failed = if remove_entry {
                        self.pending_worktree_remove_runtime_exits.remove(pane_id);
                        let restore_requested = self
                            .pending_worktree_remove_runtime_restores
                            .remove(pane_id)
                            .is_some();
                        if restore_requested {
                            worktree_restore_updates
                                .extend(self.publish_worktree_runtime_agent_release(*pane_id));
                        }
                        restore_requested && !self.respawn_shell_for_launch_pane(*pane_id, false)
                    } else {
                        false
                    };
                    if !restore_failed {
                        return worktree_restore_updates;
                    }
                }
                let previous_toast = self.state.toast.clone();
                if let Some(update) = self
                    .state
                    .publish_pane_process_exit_if_agent(*pane_id, false)
                {
                    self.sync_pane_detection_authority(*pane_id);
                    self.refresh_new_herdr_toast_context_for_update(&update, &previous_toast);
                    self.emit_pane_state_update(&update);
                }
                if self.runtime_exit_action(*pane_id) == RuntimeExitAction::RespawnShell
                    && self.respawn_shell_for_launch_pane(*pane_id, true)
                {
                    self.overlay_panes.remove(pane_id);
                    self.render_dirty.request_generic();
                    self.render_notify.notify_one();
                    return worktree_restore_updates;
                }
            }
        }

        let checkpointed_pane_exit = matches!(
            &ev,
            AppEvent::PaneDied {
                pane_id,
                exit_reason,
            } if (exit_reason.requires_session_checkpoint()
                || (*exit_reason == crate::platform::ChildExitReason::Exited
                    && (self.server_hangup_probe)()))
                && self.find_pane(*pane_id).is_some() && !self.overlay_panes.contains_key(pane_id)
        );
        if checkpointed_pane_exit {
            self.checkpoint_session_before_pane_exit();
        }

        let overlay_state = if let AppEvent::PaneDied { pane_id, .. } = &ev {
            self.overlay_panes.remove(pane_id).map(|overlay| {
                let was_overlay_active =
                    self.state
                        .is_active_pane(overlay.ws_idx, overlay.tab_idx, *pane_id);
                let tab_before_exit = self
                    .state
                    .workspaces
                    .get(overlay.ws_idx)
                    .and_then(|ws| ws.tabs.get(overlay.tab_idx));
                let was_overlay_focused_in_tab =
                    tab_before_exit.is_some_and(|tab| tab.layout.focused() == *pane_id);
                let tab_zoomed_before_exit = tab_before_exit.map(|tab| tab.zoomed);
                (
                    overlay,
                    was_overlay_active,
                    was_overlay_focused_in_tab,
                    tab_zoomed_before_exit,
                )
            })
        } else {
            None
        };

        if let AppEvent::PaneDied { pane_id, .. } = &ev {
            if let Some((ws_idx, _)) = self.find_pane(*pane_id) {
                if let Some(public_pane_id) = self.public_pane_id(ws_idx, *pane_id) {
                    self.emit_event(crate::api::schema::EventEnvelope {
                        event: crate::api::schema::EventKind::PaneExited,
                        data: crate::api::schema::EventData::PaneExited {
                            pane_id: public_pane_id,
                            workspace_id: self.public_workspace_id(ws_idx),
                        },
                    });
                }
            }
        }
        let pane_exit_layout_target = if let AppEvent::PaneDied { pane_id, .. } = &ev {
            self.find_pane(*pane_id).and_then(|(ws_idx, _)| {
                self.layout_update_target_after_pane_removal(ws_idx, *pane_id)
            })
        } else {
            None
        };

        let released_agent = if let AppEvent::HookAgentReleased {
            pane_id,
            known_agent,
            ..
        } = &ev
        {
            known_agent.map(|agent| (*pane_id, agent))
        } else {
            None
        };

        let update_ready = if let AppEvent::UpdateReady {
            version,
            install_command,
        } = &ev
        {
            Some((version.clone(), install_command.clone()))
        } else {
            None
        };
        let manifest_update_agents =
            if let AppEvent::AgentDetectionManifestsUpdated { activated, .. } = &ev {
                Some(activated.clone())
            } else {
                None
            };
        let detection_pane = match &ev {
            AppEvent::ProgramStatusChanged { pane_id, .. }
            | AppEvent::ReportedAgentShellReturned { pane_id, .. }
            | AppEvent::AgentProcessDetected { pane_id, .. }
            | AppEvent::StateChanged { pane_id, .. }
            | AppEvent::HookStateReported { pane_id, .. }
            | AppEvent::AgentSessionReported { pane_id, .. }
            | AppEvent::HookAuthorityCleared { pane_id, .. }
            | AppEvent::HookAgentReleased { pane_id, .. } => Some(*pane_id),
            _ => None,
        };
        let terminal_cwd_reported = matches!(ev, AppEvent::TerminalCwdReported { .. });
        let previous_toast = self.state.toast.clone();
        let mut pane_updates = self.state.handle_app_event(ev);
        if update_ready.is_some() {
            self.state.latest_release_notes = crate::release_notes::load_latest();
        }
        if checkpointed_pane_exit {
            self.finish_checkpointed_pane_exit();
        }
        if let Some(agents) = manifest_update_agents {
            self.reset_agent_detection_for_agents(&agents);
        }
        if let Some((pane_id, agent)) = released_agent {
            if pane_updates.iter().any(|update| update.pane_id == pane_id) {
                if let Some((ws_idx, _)) = self.find_pane(pane_id) {
                    if let Some(runtime) = self.state.runtime_for_pane_in_workspace(
                        &self.terminal_runtimes,
                        ws_idx,
                        pane_id,
                    ) {
                        runtime.begin_graceful_release(agent);
                    }
                }
            }
        }
        if let Some(pane_id) = detection_pane {
            self.sync_pane_detection_authority(pane_id);
        }
        if terminal_cwd_reported {
            self.request_git_identity_refresh(Instant::now());
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
        for update in &pane_updates {
            self.refresh_new_herdr_toast_context_for_update(update, &previous_toast);
            self.emit_pane_state_update(update);
        }
        self.sync_agent_metadata_deadline();
        if let Some((
            overlay,
            was_overlay_active,
            was_overlay_focused_in_tab,
            tab_zoomed_before_exit,
        )) = overlay_state
        {
            self.restore_overlay_after_exit(
                overlay,
                was_overlay_active,
                was_overlay_focused_in_tab,
                tab_zoomed_before_exit,
            );
        }
        if let Some((ws_idx, tab_idx)) = pane_exit_layout_target {
            self.emit_layout_updated_event(ws_idx, tab_idx);
        }

        self.sync_toast_deadline(previous_toast);
        self.shutdown_detached_terminal_runtimes();
        pane_updates.extend(worktree_restore_updates);
        pane_updates
    }

    fn reset_agent_detection_for_agents(&self, agents: &[crate::detect::Agent]) {
        if agents.is_empty() {
            return;
        }
        for (terminal_id, terminal) in &self.state.terminals {
            let Some(agent) = terminal.effective_known_agent().or(terminal.detected_agent) else {
                continue;
            };
            if !agents.contains(&agent) {
                continue;
            }
            if let Some(runtime) = self.terminal_runtimes.get(terminal_id) {
                runtime.reset_agent_detection();
            }
        }
    }

    fn reset_all_agent_detection_runtimes(&self) {
        for runtime in self.terminal_runtimes.values() {
            runtime.reset_agent_detection();
        }
    }

    pub(crate) fn refresh_new_herdr_toast_context_for_update(
        &mut self,
        update: &crate::app::actions::PaneStateUpdate,
        previous_toast: &Option<crate::app::state::ToastNotification>,
    ) {
        if !matches!(
            self.state.toast_config.delivery,
            crate::config::ToastDelivery::Herdr
        ) || self.state.toast == *previous_toast
        {
            return;
        }

        let Some(target) = self
            .state
            .toast
            .as_ref()
            .and_then(|toast| toast.target.as_ref())
        else {
            return;
        };
        if target.pane_id != update.pane_id {
            return;
        }
        let Some(ws) = self.state.workspaces.get(update.ws_idx) else {
            return;
        };
        if ws.id != target.workspace_id {
            return;
        }

        let workspace_label = ws.display_name_from(&self.state.terminals, &self.terminal_runtimes);
        let context = crate::app::actions::notification_context(
            ws,
            &workspace_label,
            update.ws_idx,
            update.pane_id,
        );
        if let Some(toast) = self.state.toast.as_mut() {
            toast.context = context;
        }
    }

    fn sync_pane_detection_authority(&self, pane_id: crate::layout::PaneId) {
        let Some((_, pane)) = self.find_pane(pane_id) else {
            return;
        };
        let terminal_id = &pane.attached_terminal_id;
        if let (Some(terminal), Some(runtime)) = (
            self.state.terminals.get(terminal_id),
            self.terminal_runtimes.get(terminal_id),
        ) {
            runtime.sync_detection_authority(terminal);
        }
    }

    fn restore_overlay_after_exit(
        &mut self,
        overlay: OverlayPaneState,
        was_overlay_active: bool,
        was_overlay_focused_in_tab: bool,
        tab_zoomed_before_exit: Option<bool>,
    ) {
        for temp_file in &overlay.temp_files {
            let _ = std::fs::remove_file(temp_file);
        }

        let Some(ws) = self.state.workspaces.get_mut(overlay.ws_idx) else {
            return;
        };
        if overlay.tab_idx >= ws.tabs.len() {
            return;
        }

        if !was_overlay_focused_in_tab {
            if let Some(tab_zoomed_before_exit) = tab_zoomed_before_exit {
                ws.tabs[overlay.tab_idx].zoomed = tab_zoomed_before_exit;
            }
            return;
        }

        if was_overlay_active {
            ws.active_tab = overlay.tab_idx;
        }
        let tab = &mut ws.tabs[overlay.tab_idx];
        if tab.panes.contains_key(&overlay.previous_focus) {
            tab.layout.focus_pane(overlay.previous_focus);
        }
        tab.zoomed = overlay.previous_zoomed;

        if was_overlay_active && self.state.active == Some(overlay.ws_idx) {
            self.state.mode = Mode::Terminal;
        }
    }

    fn runtime_exit_action(&self, pane_id: crate::layout::PaneId) -> RuntimeExitAction {
        let Some((_, pane_state)) = self.find_pane(pane_id) else {
            return RuntimeExitAction::ClosePane;
        };
        let Some(terminal) = self.state.terminals.get(&pane_state.attached_terminal_id) else {
            return RuntimeExitAction::ClosePane;
        };

        if terminal.respawn_shell_on_exit || self.should_respawn_shell_after_agent_exit(terminal) {
            RuntimeExitAction::RespawnShell
        } else {
            RuntimeExitAction::ClosePane
        }
    }

    fn should_respawn_shell_after_agent_exit(
        &self,
        terminal: &crate::terminal::TerminalState,
    ) -> bool {
        #[cfg(not(windows))]
        {
            let _ = terminal;
            false
        }

        #[cfg(windows)]
        {
            if !terminal.agent_process_exited_within(
                Instant::now(),
                WINDOWS_POWERSHELL_AGENT_EXIT_RESPAWN_GRACE,
            ) {
                return false;
            }

            crate::pane::uses_windows_powershell_pane_shell(crate::pane::PaneShellConfig::new(
                &self.state.default_shell,
                self.state.shell_mode,
            ))
        }
    }

    fn respawn_shell_for_launch_pane(
        &mut self,
        pane_id: crate::layout::PaneId,
        focus_pane: bool,
    ) -> bool {
        self.respawn_pane_runtime_focused(pane_id, RespawnTarget::Shell, focus_pane)
    }

    /// Replace a pane's process without touching the pane. Keeps the pane id,
    /// terminal id, cwd, size, launch env, layout position, label, and todos;
    /// swaps only the runtime behind `terminal_id`.
    ///
    /// `RespawnTarget::LaunchArgv` re-runs the pane's recorded launch command,
    /// `RespawnTarget::Shell` always starts a shell.
    pub(crate) fn respawn_pane_runtime(
        &mut self,
        pane_id: crate::layout::PaneId,
        target: RespawnTarget,
    ) -> bool {
        self.respawn_pane_runtime_focused(pane_id, target, false)
    }

    fn respawn_pane_runtime_focused(
        &mut self,
        pane_id: crate::layout::PaneId,
        target: RespawnTarget,
        focus_pane: bool,
    ) -> bool {
        if self.pane_resume_launching(pane_id) {
            return false;
        }
        let Some((ws_idx, prepared)) = self.prepare_respawn(pane_id, target) else {
            return false;
        };
        // A pane that runs a program keeps it when the new one does not start.
        let spawn = match self.terminal_runtimes.get(&prepared.terminal_id) {
            Some(_) => prepared.spawn.soon(),
            None => prepared.spawn,
        };
        let runtime = match spawn.run() {
            Ok(runtime) => runtime,
            Err(err) => {
                tracing::warn!(
                    pane = pane_id.raw(),
                    terminal = %prepared.terminal_id,
                    err = %err,
                    "failed to respawn pane runtime"
                );
                return false;
            }
        };
        self.install_respawn(pane_id, prepared.terminal_id, prepared.finish, runtime);
        if focus_pane {
            self.state.focus_pane_in_workspace(ws_idx, pane_id);
        }
        true
    }

    /// Whether the resume worker may be starting `pane_id`'s program, or its
    /// agent starts once the old one ended: a respawn then waits, so the pane
    /// never runs two (security review M3, Sol H8).
    pub(crate) fn pane_resume_launching(&self, pane_id: crate::layout::PaneId) -> bool {
        let launching = self.resume_queue.launching(pane_id)
            || self
                .find_pane(pane_id)
                .is_some_and(|(_, pane)| self.pane_closes.agent_waits(&pane.attached_terminal_id));
        if launching {
            tracing::warn!(
                pane = pane_id.raw(),
                "pane not respawned: its program is starting again off the server loop"
            );
        }
        launching
    }

    /// What a respawn of `pane_id` starts, without starting it: the spawn,
    /// and what to record once it runs. Reads state only.
    pub(super) fn prepare_respawn(
        &self,
        pane_id: crate::layout::PaneId,
        target: RespawnTarget,
    ) -> Option<(
        usize,
        super::pane_resume::Prepared<super::pane_resume::RespawnFinish>,
    )> {
        // A respawn starts on this Mac: never for a pane whose program runs
        // on a core machine (core-phase5 D5).
        if let Some(machine) = self.pane_machine(pane_id) {
            tracing::warn!(
                pane = pane_id.raw(),
                %machine,
                "pane not respawned: its program runs on a core machine"
            );
            return None;
        }
        let (ws_idx, pane_state) = self.find_pane(pane_id)?;
        let terminal_id = pane_state.attached_terminal_id.clone();
        let terminal = self.state.terminals.get(&terminal_id)?;

        // The pane's *current* directory, not the one it was launched in. A
        // respawn restarts where the pane actually is, and `terminal.cwd` only
        // tracks that when the shell reports it (OSC 7). Falls back to the
        // recorded cwd when the runtime cannot answer.
        let cwd = self
            .terminal_runtimes
            .get(&terminal_id)
            .and_then(|runtime| {
                runtime.refresh_cwd();
                runtime.cwd()
            })
            .unwrap_or_else(|| terminal.cwd.clone());
        // `None` for a plain shell pane, which is exactly the fallback
        // condition - no extra bookkeeping needed to tell the two apart.
        let launch_argv = match target {
            RespawnTarget::LaunchArgv => terminal.launch_argv.clone(),
            RespawnTarget::Shell => None,
        };
        let (rows, cols) = self.respawn_size(ws_idx, pane_id, &terminal_id);
        let launch_env = self.pane_launch_env(ws_idx, pane_id, Vec::new())?;
        let program = match &launch_argv {
            Some(argv) => super::pane_resume::SpawnProgram::Argv(argv.clone()),
            None => self.shell_program(),
        };
        let spawn = self.runtime_spawn(pane_id, rows, cols, cwd.clone(), launch_env, program);
        Some((
            ws_idx,
            super::pane_resume::Prepared {
                terminal_id,
                spawn,
                finish: super::pane_resume::RespawnFinish { cwd, launch_argv },
            },
        ))
    }

    /// The size a respawned pane starts at: its runtime's, else the layout's.
    pub(super) fn respawn_size(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
        terminal_id: &crate::terminal::TerminalId,
    ) -> (u16, u16) {
        self.terminal_runtimes
            .get(terminal_id)
            .map(|runtime| runtime.current_size())
            .unwrap_or_else(|| {
                self.state
                    .new_pane_size(crate::ui::NewPanePlacement::Existing {
                        ws_idx,
                        pane: pane_id,
                    })
            })
    }

    /// Whether a `PaneDied` for `pane_id` reports a runtime the pane no
    /// longer runs (fork issue 301): one a respawn or a move marked as
    /// replaced while the pane's current runtime has not exited, or any exit
    /// while the pane has no runtime and waits to start again (suspended, or
    /// its agent's resume pending). Closing the pane on such an exit would
    /// lose a pane that is about to resume.
    pub(crate) fn exit_is_of_a_replaced_runtime(&self, pane_id: crate::layout::PaneId) -> bool {
        let Some((_, pane)) = self.find_pane(pane_id) else {
            return self.respawn_replaced_runtimes.contains(&pane_id);
        };
        let current_exited = self
            .terminal_runtimes
            .get(&pane.attached_terminal_id)
            .map(crate::terminal::TerminalRuntime::exit_reported);
        if self.respawn_replaced_runtimes.contains(&pane_id) {
            return current_exited != Some(true);
        }
        current_exited.is_none()
            && !self
                .pending_worktree_remove_runtime_exits
                .contains_key(&pane_id)
            && self
                .state
                .terminals
                .get(&pane.attached_terminal_id)
                .is_some_and(|terminal| {
                    terminal.is_suspended() || terminal.pending_agent_resume_plan.is_some()
                })
    }

    /// Whether the pane's current runtime has reported no exit, so an exit
    /// event now is not its own.
    fn exit_is_unreported(&self, pane_id: crate::layout::PaneId) -> bool {
        self.find_pane(pane_id)
            .and_then(|(_, pane)| self.terminal_runtimes.get(&pane.attached_terminal_id))
            .is_some_and(|runtime| !runtime.exit_reported())
    }

    /// Installs a respawn's runtime behind its terminal id, keeping the pane.
    pub(super) fn install_respawn(
        &mut self,
        pane_id: crate::layout::PaneId,
        terminal_id: crate::terminal::TerminalId,
        finish: super::pane_resume::RespawnFinish,
        runtime: crate::terminal::TerminalRuntime,
    ) {
        self.cancel_idle_moves_of(&terminal_id);
        let new_location = core_location(&runtime);
        let replaced = self.terminal_runtimes.insert(terminal_id.clone(), runtime);
        self.tell_if_core_location_changed(pane_id, replaced.as_ref(), new_location);
        if let Some(replaced) = replaced {
            // The replaced process is still alive here; killing it makes it
            // report an exit that names this pane. Absorb that one event so the
            // exit-action path does not close a pane that is already running
            // its replacement.
            if replaced.child_pid().is_some() {
                self.respawn_replaced_runtimes.insert(pane_id);
            }
            self.end_closed_runtime(replaced);
        }
        if let Some(terminal) = self.state.terminals.get_mut(&terminal_id) {
            // The pane is genuinely rooted here now, so the recorded cwd
            // follows it rather than persisting the launch directory.
            terminal.cwd = finish.cwd;
            terminal.hold = None;
            terminal.clear_agent_runtime_identity_after_respawn();
            // The clear drops `launch_argv` because the agent-exit path leaves a
            // shell behind. Here the command is what came back, so put it
            // back - otherwise a second respawn would silently degrade to a
            // shell.
            if let Some(argv) = finish.launch_argv {
                terminal.launch_argv = Some(argv);
            }
        }
        self.schedule_session_save();
    }

    /// `pane.updated` when the pane's program now runs at another core
    /// terminal than the runtime it replaced (a respawn or a resume that
    /// started a new program): a screen that follows panes by `core_address`
    /// (a Rex block running `hc attach`) opens the new one (rex-viewer D7).
    pub(super) fn tell_if_core_location_changed(
        &mut self,
        pane_id: crate::layout::PaneId,
        replaced: Option<&crate::terminal::TerminalRuntime>,
        new_location: Option<(String, String)>,
    ) {
        if replaced.and_then(core_location) == new_location {
            return;
        }
        if let Some((ws_idx, _)) = self.find_pane(pane_id) {
            self.emit_pane_updated(ws_idx, pane_id);
        }
    }

    /// The command that would resume this pane's agent, or `None` when it has
    /// no agent session herdr can resume. The same plan `agent_session.
    /// restore_argv` previews, with the model and effort a Claude pane's footer
    /// shows now, so `pane respawn --resume` types what `pane get` shows.
    pub(crate) fn pane_agent_resume_plan(
        &self,
        pane_id: crate::layout::PaneId,
    ) -> Option<crate::agent_resume::AgentResumePlan> {
        let (_, pane_state) = self.find_pane(pane_id)?;
        let terminal_id = &pane_state.attached_terminal_id;
        let plan = self
            .state
            .terminals
            .get(terminal_id)?
            .restore_plan_preview()?;
        let footer = (plan.agent == "claude")
            .then(|| self.terminal_runtimes.get(terminal_id))
            .flatten()
            .map(|runtime| runtime.detection_text())
            .unwrap_or_default();
        Some(crate::agent_resume::AgentResumePlan {
            argv: crate::agent_resume::argv_with_live_footer(&plan.agent, &plan.argv, &footer),
            ..plan
        })
    }

    /// Another pane that runs or holds the agent session this pane would
    /// resume (fork issue 426), found on demand from the panes' recorded
    /// sessions: the same key a restore reserves a session by
    /// (`AgentResumePlan::dedupe_key`), so no second registry can drift.
    /// A pane holds a session while its agent runs, while its resume is
    /// starting, and, with `count_suspended`, while it is suspended (the
    /// agent it ran may still run). A suspended pane resuming itself passes
    /// `false`, so two suspended panes never block each other.
    pub(crate) fn agent_session_holder(
        &self,
        pane_id: crate::layout::PaneId,
        count_suspended: bool,
    ) -> Option<AgentSessionHolder> {
        let key = self.pane_agent_resume_plan(pane_id)?.dedupe_key;
        let own_terminal = self.find_pane(pane_id)?.1.attached_terminal_id.clone();
        self.state
            .workspaces
            .iter()
            .enumerate()
            .flat_map(|(ws_idx, ws)| {
                ws.tabs.iter().flat_map(move |tab| {
                    tab.panes
                        .iter()
                        .map(move |(other, pane)| (ws_idx, *other, &pane.attached_terminal_id))
                })
            })
            .filter(|(_, other, terminal_id)| *other != pane_id && **terminal_id != own_terminal)
            .find_map(|(ws_idx, other, terminal_id)| {
                let terminal = self.state.terminals.get(terminal_id)?;
                let suspended = terminal.is_suspended();
                let holds = if suspended {
                    count_suspended
                } else {
                    terminal.detected_agent.is_some()
                        || terminal.pending_agent_resume_plan.is_some()
                };
                (holds && terminal.restore_plan_preview()?.dedupe_key == key).then(|| {
                    AgentSessionHolder {
                        public_pane_id: self
                            .public_pane_id(ws_idx, other)
                            .unwrap_or_else(|| format!("pane {}", other.raw())),
                        suspended,
                    }
                })
            })
    }

    /// Restart a pane's process onto this server and resume its agent the way
    /// a restore does: a fresh shell in the pane's directory types the agent's
    /// resume command, with its session, name and launch flags. Keeps
    /// the pane id, terminal id, label, todos and the agent's records.
    /// Returns the agent's label, or `None` (nothing changed) when the pane has
    /// no agent session herdr can resume
    /// (fork issue 238).
    pub(crate) fn respawn_pane_agent(&mut self, pane_id: crate::layout::PaneId) -> Option<String> {
        if self.pane_resume_launching(pane_id) {
            return None;
        }
        // Its shell would type the resume command on this Mac (core-phase5 D5).
        if self.pane_machine(pane_id).is_some() {
            return None;
        }
        let plan = self.pane_agent_resume_plan(pane_id)?;
        let (ws_idx, pane_state) = self.find_pane(pane_id)?;
        let terminal_id = pane_state.attached_terminal_id.clone();
        if !self.state.terminals.contains_key(&terminal_id) {
            return None;
        }
        // The directory the agent runs in now, as a session save records it.
        let cwd = self
            .terminal_runtimes
            .get(&terminal_id)
            .and_then(|runtime| runtime.cwd_for_persistence())
            .or_else(|| {
                self.state
                    .terminals
                    .get(&terminal_id)
                    .map(|t| t.cwd.clone())
            })?;
        let (rows, cols) = self.respawn_size(ws_idx, pane_id, &terminal_id);
        let agent = plan.agent.clone();
        let terminal = self.mark_agent_respawned(&terminal_id, cwd, &agent)?;
        terminal.pending_agent_resume_plan = Some(plan);
        if let Some(replaced) = self.terminal_runtimes.remove(&terminal_id) {
            // Same as a respawn: absorb the exit the stopped process reports.
            if replaced.child_pid().is_some() {
                self.respawn_replaced_runtimes.insert(pane_id);
            }
            self.end_before_agent_starts(replaced, terminal_id, (rows, cols));
        } else {
            // It runs nothing: it was suspended, moved or never came back. It
            // has the time of a restore.
            self.start_respawned_agent(&terminal_id, (rows, cols), false);
        }
        self.schedule_session_save();
        Some(agent)
    }

    pub(super) fn start_respawned_agent(
        &mut self,
        terminal_id: &crate::terminal::TerminalId,
        size: (u16, u16),
        soon: bool,
    ) {
        if !self.start_agent_of_terminal(terminal_id, size, true, soon) {
            // Not started yet (for example no screen size): the pending-resume
            // loop starts it as it does after a restore.
            self.sync_pending_agent_resume_deadline(std::time::Instant::now());
        }
    }

    /// What an agent respawn records on the pane before its shell types
    /// the resume command: its directory, no hold or error, and the agent,
    /// shown idle at once as a restored pane is.
    pub(super) fn mark_agent_respawned(
        &mut self,
        terminal_id: &crate::terminal::TerminalId,
        cwd: std::path::PathBuf,
        agent: &str,
    ) -> Option<&mut crate::terminal::TerminalState> {
        let detected = crate::detect::parse_agent_label(agent);
        let terminal = self.state.terminals.get_mut(terminal_id)?;
        terminal.cwd = cwd;
        terminal.restore_error = None;
        terminal.hold = None;
        if let Some(detected) = detected {
            let _ = terminal.set_detected_state_with_screen_signals_at(
                Some(detected),
                crate::detect::AgentState::Idle,
                false,
                false,
                false,
                false,
                std::time::Instant::now(),
            );
        }
        terminal.revision = terminal.revision.saturating_add(1);
        Some(terminal)
    }

    pub(crate) fn claim_worktree_runtime_restore_failure(
        &mut self,
        pane_id: crate::layout::PaneId,
        operation_id: u64,
    ) -> bool {
        if self.pending_worktree_remove_runtime_restores.get(&pane_id) != Some(&operation_id) {
            return false;
        }
        self.pending_worktree_remove_runtime_restores
            .remove(&pane_id);
        self.pending_worktree_remove_runtime_exits.remove(&pane_id);
        true
    }

    pub(crate) fn publish_worktree_runtime_agent_release(
        &mut self,
        pane_id: crate::layout::PaneId,
    ) -> Option<crate::app::actions::PaneStateUpdate> {
        self.state.pending_agent_notifications.remove(&pane_id);
        let previous_toast = self.state.toast.clone();
        let update = self
            .state
            .publish_pane_process_exit_if_agent(pane_id, true)?;
        self.sync_pane_detection_authority(pane_id);
        self.refresh_new_herdr_toast_context_for_update(&update, &previous_toast);
        self.emit_pane_state_update(&update);
        Some(update)
    }

    fn queue_worktree_runtime_restore_failed(
        &self,
        pane_id: crate::layout::PaneId,
        operation_id: u64,
    ) {
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            let _ = event_tx
                .send(AppEvent::WorktreeRuntimeRestoreFailed {
                    pane_id,
                    operation_id,
                })
                .await;
        });
    }

    pub(crate) fn emit_pane_state_update(&mut self, update: &crate::app::actions::PaneStateUpdate) {
        let Some(pane_id) = self.public_pane_id(update.ws_idx, update.pane_id) else {
            return;
        };
        let workspace_id = self.public_workspace_id(update.ws_idx);

        if update.agent_name_changed {
            self.emit_pane_updated(update.ws_idx, update.pane_id);
        }

        if update.previous_agent_label != update.agent_label || update.agent_released {
            self.emit_event(crate::api::schema::EventEnvelope {
                event: crate::api::schema::EventKind::PaneAgentDetected,
                data: crate::api::schema::EventData::PaneAgentDetected {
                    pane_id: pane_id.clone(),
                    workspace_id: workspace_id.clone(),
                    agent: update.agent_label.clone(),
                    released: update.agent_released,
                    final_status: update.agent_release_status,
                },
            });
        }

        self.mirror_pane_core_status(update.ws_idx, update.pane_id);

        let previous_agent_status = pane_agent_status(update.previous_state, update.previous_seen);
        let agent_status = self
            .state
            .workspaces
            .get(update.ws_idx)
            .and_then(|ws| ws.pane_state(update.pane_id))
            .map(|pane| pane_agent_status(update.state, pane.seen))
            .unwrap_or_else(|| pane_agent_status(update.state, update.seen));

        if previous_agent_status != agent_status
            || update.previous_presentation != update.presentation
        {
            let presentation = update.presentation.clone();
            self.emit_event(crate::api::schema::EventEnvelope {
                event: crate::api::schema::EventKind::PaneAgentStatusChanged,
                data: crate::api::schema::EventData::PaneAgentStatusChanged {
                    pane_id,
                    workspace_id,
                    agent_status,
                    agent: update.agent_label.clone(),
                    title: presentation.title,
                    display_agent: presentation.display_agent,
                    state_labels: presentation.state_labels,
                },
            });
        }
    }

    /// Emit `notification.posted` for log entries appended since the last
    /// call. Every `post_notification` site is followed by
    /// `sync_toast_deadline` (required to arm the toast timer), which calls
    /// this, so posts cannot go unemitted.
    pub(crate) fn emit_pending_notification_events(&mut self) {
        for entry in self.state.notification_log.take_pending_events() {
            let notification = self.notification_info(&entry);
            self.emit_event(crate::api::schema::EventEnvelope {
                event: crate::api::schema::EventKind::NotificationPosted,
                data: crate::api::schema::EventData::NotificationPosted { notification },
            });
        }
    }

    fn notification_info(
        &self,
        entry: &crate::app::state::NotificationEntry,
    ) -> crate::api::schema::NotificationInfo {
        let kind = match entry.kind {
            ToastKind::NeedsAttention => crate::api::schema::NotificationKind::NeedsAttention,
            ToastKind::Finished => crate::api::schema::NotificationKind::Finished,
            ToastKind::UpdateInstalled => crate::api::schema::NotificationKind::UpdateInstalled,
        };
        let workspace_id = entry
            .target
            .as_ref()
            .map(|target| target.workspace_id.clone());
        let pane_id = entry.target.as_ref().and_then(|target| {
            let ws_idx = self
                .state
                .workspaces
                .iter()
                .position(|workspace| workspace.id == target.workspace_id)?;
            self.public_pane_id(ws_idx, target.pane_id)
        });
        crate::api::schema::NotificationInfo {
            id: entry.id,
            kind,
            title: entry.title.clone(),
            context: entry.context.clone(),
            workspace_id,
            pane_id,
            posted_at_unix: entry.posted_at_unix,
            read: entry.read,
            level: entry.note.map(|note| note.level.name().to_owned()),
        }
    }

    fn handle_notification_list(&mut self, id: String) -> String {
        let entries: Vec<crate::app::state::NotificationEntry> = self
            .state
            .notification_log
            .entries_newest_first()
            .cloned()
            .collect();
        let notifications = entries
            .iter()
            .map(|entry| self.notification_info(entry))
            .collect();
        responses::encode_success(
            id,
            crate::api::schema::ResponseResult::NotificationList {
                notifications,
                unread_count: self.state.notification_log.unread_count() as u64,
            },
        )
    }

    fn handle_notification_mark_seen(
        &mut self,
        id: String,
        params: crate::api::schema::NotificationMarkSeenParams,
    ) -> String {
        let changed = match params.id {
            Some(entry_id) => self.state.notification_log.mark_read(entry_id),
            None => self.state.notification_log.mark_all_seen(),
        };
        self.settle_update_note();
        responses::encode_success(
            id,
            crate::api::schema::ResponseResult::NotificationMarkSeen {
                changed,
                unread_count: self.state.notification_log.unread_count() as u64,
            },
        )
    }

    fn handle_notification_mark_seen_many(
        &mut self,
        id: String,
        params: crate::api::schema::NotificationMarkSeenManyParams,
    ) -> String {
        // More ids than the log keeps cannot all be entries.
        let limit = crate::app::state::NOTIFICATION_LOG_CAPACITY;
        if params.ids.len() > limit {
            return responses::encode_error(
                id,
                "invalid_params",
                format!("ids must name at most {limit} entries"),
            );
        }
        let changed = self.state.notification_log.mark_many_read(&params.ids);
        self.settle_update_note();
        responses::encode_success(
            id,
            crate::api::schema::ResponseResult::NotificationMarkSeen {
                changed,
                unread_count: self.state.notification_log.unread_count() as u64,
            },
        )
    }

    fn handle_notification_clear(&mut self, id: String) -> String {
        let cleared = self.state.notification_log.clear() as u64;
        self.settle_update_note();
        responses::encode_success(
            id,
            crate::api::schema::ResponseResult::NotificationCleared { cleared },
        )
    }

    pub(crate) fn sync_toast_deadline(
        &mut self,
        previous_toast: Option<crate::app::state::ToastNotification>,
    ) {
        self.emit_pending_notification_events();
        if self.state.toast != previous_toast {
            let durations = self.state.toast_config.herdr;
            self.toast_deadline = self.state.toast.as_ref().and_then(|toast| {
                let seconds = match toast.kind {
                    ToastKind::NeedsAttention => durations.needs_attention_seconds,
                    ToastKind::Finished => durations.finished_seconds,
                    ToastKind::UpdateInstalled => durations.update_seconds,
                };
                // 0 keeps the toast visible until clicked or replaced.
                (seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds))
            });
        }
    }

    pub(crate) fn refresh_agent_notification_delivery_contexts(
        &mut self,
        deliveries: &mut [crate::app::state::AgentNotificationDelivery],
    ) {
        for delivery in deliveries {
            let Some(ws_idx) = self
                .state
                .workspaces
                .iter()
                .position(|ws| ws.id == delivery.workspace_id)
            else {
                continue;
            };
            let ws = &self.state.workspaces[ws_idx];
            let workspace_label =
                ws.display_name_from(&self.state.terminals, &self.terminal_runtimes);
            let context = crate::app::actions::notification_context(
                ws,
                &workspace_label,
                ws_idx,
                delivery.pane_id,
            );
            if let Some(toast) = delivery.toast.as_mut() {
                toast.context = context.clone();
            }
            if let Some(toast) = delivery.client_notification.as_mut() {
                toast.context = context.clone();
            }
            if let Some(toast) = self.state.toast.as_mut() {
                if toast.target.as_ref().is_some_and(|target| {
                    target.workspace_id == delivery.workspace_id
                        && target.pane_id == delivery.pane_id
                }) {
                    toast.context = context;
                }
            }
        }
    }

    pub(super) fn emit_event(&mut self, event: crate::api::schema::EventEnvelope) {
        self.run_plugin_event_hooks(&event);
        self.event_hub.push(event);
    }

    pub(crate) fn emit_pane_updated(&mut self, ws_idx: usize, pane_id: crate::layout::PaneId) {
        if let Some(pane) = self.pane_info(ws_idx, pane_id) {
            self.emit_event(crate::api::schema::EventEnvelope {
                event: crate::api::schema::EventKind::PaneUpdated,
                data: crate::api::schema::EventData::PaneUpdated { pane },
            });
        }
    }

    pub(crate) fn emit_workspace_token_updated(&mut self, ws_idx: usize) {
        // Token updates bypass plugin hooks so a hook cannot refresh its own
        // token and recursively trigger workspace.updated.
        self.event_hub.push(crate::api::schema::EventEnvelope {
            event: crate::api::schema::EventKind::WorkspaceMetadataUpdated,
            data: crate::api::schema::EventData::WorkspaceMetadataUpdated {
                workspace: self.workspace_info(ws_idx),
            },
        });
    }

    pub(crate) fn sync_focus_events(&mut self) {
        self.sync_focus_events_with_outer_event(None);
    }

    pub(crate) fn accept_current_focus_without_events(&mut self) {
        self.last_focus = self.state.active.and_then(|idx| {
            self.state
                .workspaces
                .get(idx)
                .and_then(|workspace| workspace.focused_pane_id().map(|pane_id| (idx, pane_id)))
        });
    }

    pub(crate) fn accept_current_focus_with_api_events(&mut self) {
        let current_focus = self.state.active.and_then(|idx| {
            self.state
                .workspaces
                .get(idx)
                .and_then(|workspace| workspace.focused_pane_id().map(|pane_id| (idx, pane_id)))
        });
        if current_focus == self.last_focus {
            return;
        }
        self.last_focus = current_focus;
        if let Some((ws_idx, pane_id)) = current_focus {
            self.emit_focus_api_events(ws_idx, pane_id);
        }
    }

    pub(crate) fn emit_focus_api_events(&mut self, ws_idx: usize, pane_id: crate::layout::PaneId) {
        self.emit_event(crate::api::schema::EventEnvelope {
            event: crate::api::schema::EventKind::WorkspaceFocused,
            data: crate::api::schema::EventData::WorkspaceFocused {
                workspace_id: self.public_workspace_id(ws_idx),
            },
        });
        if let Some(tab_id) = self.public_tab_id(ws_idx, self.state.workspaces[ws_idx].active_tab) {
            self.emit_event(crate::api::schema::EventEnvelope {
                event: crate::api::schema::EventKind::TabFocused,
                data: crate::api::schema::EventData::TabFocused {
                    tab_id,
                    workspace_id: self.public_workspace_id(ws_idx),
                },
            });
        }
        if let Some(public_pane_id) = self.public_pane_id(ws_idx, pane_id) {
            self.emit_event(crate::api::schema::EventEnvelope {
                event: crate::api::schema::EventKind::PaneFocused,
                data: crate::api::schema::EventData::PaneFocused {
                    pane_id: public_pane_id,
                    workspace_id: self.public_workspace_id(ws_idx),
                },
            });
        }
    }

    fn sync_focus_events_with_outer_event(
        &mut self,
        outer_event: Option<crate::ghostty::FocusEvent>,
    ) {
        let current_focus = self.state.active.and_then(|idx| {
            self.state
                .workspaces
                .get(idx)
                .and_then(|ws| ws.focused_pane_id().map(|pane_id| (idx, pane_id)))
        });
        if current_focus == self.last_focus {
            if let (Some((ws_idx, pane_id)), Some(event)) = (current_focus, outer_event) {
                self.send_pane_focus_event(ws_idx, pane_id, event);
            }
            return;
        }

        if let Some((ws_idx, pane_id)) = self.last_focus {
            self.send_pane_focus_event(ws_idx, pane_id, crate::ghostty::FocusEvent::Lost);
        }
        if let Some((ws_idx, pane_id)) = current_focus {
            let event = outer_event.unwrap_or_else(|| {
                if self.state.outer_terminal_focus == Some(false) {
                    crate::ghostty::FocusEvent::Lost
                } else {
                    crate::ghostty::FocusEvent::Gained
                }
            });
            self.send_pane_focus_event(ws_idx, pane_id, event);
            self.emit_focus_api_events(ws_idx, pane_id);
        }

        self.last_focus = current_focus;
    }

    pub(crate) fn send_pane_focus_event(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
        event: crate::ghostty::FocusEvent,
    ) {
        let Some(runtime) = self.state.workspaces.get(ws_idx).and_then(|_| {
            self.state
                .runtime_for_pane_in_workspace(&self.terminal_runtimes, ws_idx, pane_id)
        }) else {
            return;
        };
        runtime.try_send_focus_event(event);
    }

    #[cfg(test)]
    pub(crate) fn handle_api_request(&mut self, request: crate::api::schema::Request) -> String {
        self.drain_all_internal_events();
        self.handle_api_request_after_internal_events_drained(request)
    }

    pub(crate) fn handle_api_request_after_internal_events_drained(
        &mut self,
        request: crate::api::schema::Request,
    ) -> String {
        self.sync_pending_terminal_titles();
        use crate::api::schema::{
            ErrorBody, ErrorResponse, Method, ResponseResult, SuccessResponse,
        };

        let response = match request.method {
            Method::ServerStop(_) => {
                self.state.should_quit = true;
                SuccessResponse {
                    id: request.id,
                    result: ResponseResult::Ok {},
                }
            }
            Method::ServerSshAgentRegister(_) => {
                return responses::encode_error(
                    request.id,
                    "connection_local_only",
                    "SSH agent registration requires a persistent local JSON API connection",
                );
            }
            Method::ServerLiveHandoff(_) => {
                let response = ErrorResponse {
                    id: request.id,
                    error: ErrorBody {
                        code: "unsupported_in_app_mode".into(),
                        message: "live handoff is only supported by the headless server".into(),
                    },
                };
                return serde_json::to_string(&response).unwrap_or_else(|_| "{}".to_string());
            }
            Method::ServerReloadConfig(_) => {
                let report = self.reload_config();
                SuccessResponse {
                    id: request.id,
                    result: ResponseResult::ConfigReload {
                        status: report.status,
                        diagnostics: report.diagnostics,
                    },
                }
            }
            Method::ServerAgentManifests(_) => {
                self.state.refresh_agent_manifest_summaries();
                let update_status = crate::detect::manifest_update::load_status();
                SuccessResponse {
                    id: request.id,
                    result: ResponseResult::AgentManifestStatus {
                        last_check_unix: update_status.last_check_unix,
                        last_result: update_status.last_result.clone(),
                        manifests: self
                            .state
                            .agent_manifest_summaries
                            .clone()
                            .into_iter()
                            .map(|summary| agent_manifest_info(summary, &update_status))
                            .collect(),
                    },
                }
            }
            Method::ServerReloadAgentManifests(_) => {
                let summaries = crate::detect::manifest::reload_manifests();
                self.state.agent_manifest_summaries = summaries.clone();
                let update_status = crate::detect::manifest_update::load_status();
                self.reset_all_agent_detection_runtimes();
                SuccessResponse {
                    id: request.id,
                    result: ResponseResult::AgentManifestReload {
                        manifests: summaries
                            .into_iter()
                            .map(|summary| agent_manifest_info(summary, &update_status))
                            .collect(),
                    },
                }
            }
            Method::NotificationShow(params) => {
                return self.handle_notification_show(request.id, params);
            }
            Method::ReleaseNotesDismiss(params) => {
                let Some(notes) = self.state.latest_release_notes.as_ref() else {
                    return responses::encode_error(
                        request.id,
                        "stale_release_notes",
                        "the release notes are no longer current",
                    );
                };
                if notes.version != params.version {
                    return responses::encode_error(
                        request.id,
                        "stale_release_notes",
                        "the release notes are no longer current",
                    );
                }
                let preview = notes.preview;
                self.mark_release_notes_seen(preview);
                return responses::encode_success(request.id, ResponseResult::Ok {});
            }
            Method::ProductAnnouncementDismiss(params) => {
                let matches_current =
                    self.state
                        .product_announcement
                        .as_ref()
                        .is_some_and(|announcement| {
                            announcement.version == params.version && announcement.id == params.id
                        });
                if !matches_current {
                    return responses::encode_error(
                        request.id,
                        "stale_announcement",
                        "the product announcement is no longer current",
                    );
                }
                self.dismiss_product_announcement();
                return responses::encode_success(request.id, ResponseResult::Ok {});
            }
            Method::CommandInvoke(params) => {
                return self.handle_command_invoke(request.id, params);
            }
            Method::NotificationList(_) => {
                return self.handle_notification_list(request.id);
            }
            Method::NotificationMarkSeen(params) => {
                return self.handle_notification_mark_seen(request.id, params);
            }
            Method::NotificationMarkSeenMany(params) => {
                return self.handle_notification_mark_seen_many(request.id, params);
            }
            Method::NotificationClear(_) => {
                return self.handle_notification_clear(request.id);
            }
            Method::TodoList(params) => {
                return self.handle_todo_list(request.id, params);
            }
            Method::TodoAdd(params) => {
                return self.handle_todo_add(request.id, params);
            }
            Method::TodoUpdate(params) => {
                return self.handle_todo_update(request.id, params);
            }
            Method::TodoRemove(params) => {
                return self.handle_todo_remove(request.id, params);
            }
            Method::TodoClear(params) => {
                return self.handle_todo_clear(request.id, params);
            }
            Method::TaskList(params) => {
                return self.handle_task_list(request.id, params);
            }
            Method::TaskShow(params) => {
                return self.handle_task_show(request.id, params);
            }
            Method::TaskAdd(params) => {
                return self.handle_task_add(request.id, params);
            }
            Method::TaskUpdate(params) => {
                return self.handle_task_update(request.id, params);
            }
            Method::TaskDone(params) => {
                return self.handle_task_done(request.id, params);
            }
            Method::TaskDrop(params) => {
                return self.handle_task_drop(request.id, params);
            }
            Method::TaskReopen(params) => {
                return self.handle_task_reopen(request.id, params);
            }
            Method::TaskBind(params) => {
                return self.handle_task_bind(request.id, params);
            }
            Method::TaskWriteStatus(params) => {
                return self.handle_task_write_status(request.id, params);
            }
            Method::TaskMigrateTodos(params) => {
                return self.handle_task_migrate_todos(request.id, params);
            }
            Method::TaskConflicts(_) => {
                return self.handle_task_conflicts(request.id);
            }
            Method::IssueList(params) => {
                return self.handle_issue_list(request.id, params);
            }
            Method::AskList(params) => {
                return self.handle_ask_list(request.id, params);
            }
            Method::AskAnswerTask(_) => {
                return responses::encode_error(
                    request.id,
                    "invalid_request",
                    "ask.answer_task requests are handled asynchronously by the app runtime",
                );
            }
            Method::TaskResolveConflict(params) => {
                return self.handle_task_resolve_conflict(request.id, params);
            }
            Method::ClientWindowTitleSet(_) | Method::ClientWindowTitleClear(_) => {
                return responses::encode_success(
                    request.id,
                    ResponseResult::ClientWindowTitle {
                        changed: false,
                        reason: crate::api::schema::ClientWindowTitleReason::NoForegroundClient,
                    },
                );
            }
            // The client table lives on the headless server; without one nothing is attached.
            Method::ClientList(_) => {
                return responses::encode_success(
                    request.id,
                    ResponseResult::ClientList {
                        clients: Vec::new(),
                    },
                );
            }
            Method::SessionSnapshot(_) => return self.handle_session_snapshot(request.id),
            Method::WorkspaceList(_) => return self.handle_workspace_list(request.id),
            Method::WorkspaceGet(target) => return self.handle_workspace_get(request.id, target),
            Method::WorkspaceCreate(params) => {
                let on_machine = params.on.is_some();
                let response = self.handle_workspace_create(request.id, params);
                return self.after_machine_spawn(on_machine, response);
            }
            Method::WorkspaceFocus(target) => {
                return self.handle_workspace_focus(request.id, target);
            }
            Method::WorkspacePin(target) => {
                return self.handle_workspace_pin(request.id, target, true);
            }
            Method::WorkspaceUnpin(target) => {
                return self.handle_workspace_pin(request.id, target, false);
            }
            Method::WorkspaceRename(params) => {
                return self.handle_workspace_rename(request.id, params);
            }
            Method::WorkspaceSetAppearance(params) => {
                return self.handle_workspace_set_appearance(request.id, params);
            }
            Method::WorkspaceSaveAppearance(params) => {
                return self.handle_workspace_save_appearance(request.id, params);
            }
            Method::WorkspaceMove(params) => {
                return self.handle_workspace_move(request.id, params);
            }
            Method::WorkspaceMoveBlock(params) => {
                return self.handle_workspace_move_block(request.id, params);
            }
            Method::WorkspaceReportMetadata(params) => {
                return self.handle_workspace_report_metadata(request.id, params);
            }
            Method::WorkspaceClose(target) => {
                return self.handle_workspace_close(request.id, target);
            }
            Method::WorktreeList(_) | Method::WorktreeOpen(_) => {
                return responses::encode_error(
                    request.id,
                    "invalid_request",
                    "worktree discovery is handled asynchronously by the app runtime",
                );
            }
            Method::WorktreeCreate(params) => {
                let _ = params;
                return responses::encode_error(
                    request.id,
                    "invalid_request",
                    "worktree.create is handled asynchronously by the app runtime",
                );
            }
            Method::WorktreeRemove(params) => {
                let _ = params;
                return responses::encode_error(
                    request.id,
                    "invalid_request",
                    "worktree.remove is handled asynchronously by the app runtime",
                );
            }
            Method::TabList(params) => return self.handle_tab_list(request.id, params),
            Method::TabGet(target) => return self.handle_tab_get(request.id, target),
            Method::TabCreate(params) => {
                let on_machine = params.on.is_some();
                let response = self.handle_tab_create(request.id, params);
                return self.after_machine_spawn(on_machine, response);
            }
            Method::TabFocus(target) => return self.handle_tab_focus(request.id, target),
            Method::TabRename(params) => return self.handle_tab_rename(request.id, params),
            Method::TabSync(params) => return self.handle_tab_sync(request.id, params),
            Method::PaneSync(params) => return self.handle_pane_sync(request.id, params),
            Method::PaneSyncPair(params) => return self.handle_pane_sync_pair(request.id, params),
            Method::TabMove(params) => return self.handle_tab_move(request.id, params),
            Method::TabClose(params) => return self.handle_tab_close(request.id, params),
            Method::AgentList(params) => return self.handle_agent_list(request.id, params),
            Method::AgentGet(target) => return self.handle_agent_get(request.id, target),
            Method::AgentFocus(target) => return self.handle_agent_focus(request.id, target),
            Method::AgentPin(target) => return self.handle_agent_pin(request.id, target, true),
            Method::AgentUnpin(target) => return self.handle_agent_pin(request.id, target, false),
            Method::AgentRename(params) => return self.handle_agent_rename(request.id, params),
            Method::AgentViewSet(params) => return self.handle_agent_view_set(request.id, params),
            Method::AgentViewClear(params) => {
                return self.handle_agent_view_clear(request.id, params);
            }
            Method::AgentStart(params) => return self.handle_agent_start(request.id, params),
            Method::AgentPrompt(_) => {
                return responses::encode_error(
                    request.id,
                    "invalid_request",
                    "agent.prompt is handled asynchronously by the app runtime",
                );
            }
            Method::AgentMessage(_) => {
                return responses::encode_error(
                    request.id,
                    "invalid_request",
                    "agent.message is handled asynchronously by the app runtime",
                );
            }
            Method::AgentWait(_) => {
                return responses::encode_error(
                    request.id,
                    "invalid_request",
                    "agent.wait is handled by the api server",
                );
            }
            Method::AgentRead(params) => return self.handle_agent_read(request.id, params),
            Method::AgentExplain(target) => return self.handle_agent_explain(request.id, target),
            Method::AgentSendKeys(params) => {
                return self.handle_agent_send_keys(request.id, params);
            }
            Method::PaneSplit(params) => {
                let on_machine = params.on.is_some();
                let response = self.handle_pane_split(request.id, params);
                return self.after_machine_spawn(on_machine, response);
            }
            Method::PaneSwap(params) => return self.handle_pane_swap(request.id, params),
            Method::PaneMove(params) => return self.handle_pane_move(request.id, params),
            Method::PaneZoom(params) => return self.handle_pane_zoom(request.id, params),
            Method::PaneLayout(params) => return self.handle_pane_layout(request.id, params),
            Method::PaneProcessInfo(params) => {
                return self.handle_pane_process_info(request.id, params);
            }
            Method::LayoutExport(params) => return self.handle_layout_export(request.id, params),
            Method::LayoutApply(params) => return self.handle_layout_apply(request.id, params),
            Method::LayoutSetSplitRatio(params) => {
                return self.handle_layout_set_split_ratio(request.id, params);
            }
            Method::LayoutBalance(params) => {
                return self.handle_layout_balance(request.id, params);
            }
            Method::LayoutApplyPreset(params) => {
                return self.handle_layout_apply_preset(request.id, params);
            }
            Method::LayoutSetPreset(params) => {
                return self.handle_layout_set_preset(request.id, params);
            }
            Method::PaneNeighbor(params) => return self.handle_pane_neighbor(request.id, params),
            Method::PaneEdges(params) => return self.handle_pane_edges(request.id, params),
            Method::PaneFocusDirection(params) => {
                return self.handle_pane_focus_direction(request.id, params);
            }
            Method::PaneResize(params) => return self.handle_pane_resize(request.id, params),
            Method::PaneScroll(params) => return self.handle_pane_scroll(request.id, params),
            Method::PaneScrollApplication(params) => {
                return self.handle_pane_scroll_application(request.id, params);
            }
            Method::PaneScrollToLastAnswer(_) => {
                return responses::encode_error(
                    request.id,
                    "invalid_request",
                    "pane.scroll_to_last_answer is handled by the server loop",
                );
            }
            Method::PaneClear(target) => return self.handle_pane_clear(request.id, target),
            Method::PaneEditScrollback(target) => {
                return self.handle_pane_edit_scrollback(request.id, target);
            }
            Method::PaneSelectionRead(params) => {
                return self.handle_pane_selection_read(request.id, params);
            }
            Method::PaneCopyMotion(params) => {
                return self.handle_pane_copy_motion(request.id, params);
            }
            Method::PaneCopySearch(params) => {
                return self.handle_pane_copy_search(request.id, params);
            }
            Method::PaneList(params) => return self.handle_pane_list(request.id, params),
            Method::PaneMarkSeen(params) => return self.handle_pane_mark_seen(request.id, params),
            Method::PaneCurrent(params) => return self.handle_pane_current(request.id, params),
            Method::PaneGet(target) => return self.handle_pane_get(request.id, target),
            Method::PaneFocus(target) => return self.handle_pane_focus(request.id, target),
            Method::PaneInputSet(params) => return self.handle_pane_input_set(request.id, params),
            Method::PaneLinkResolve(params) => {
                return self.handle_pane_link_resolve(request.id, params);
            }
            Method::PaneLinkActivate(params) => {
                return self.handle_pane_link_activate(request.id, params);
            }
            Method::PaneRename(params) => return self.handle_pane_rename(request.id, params),
            Method::PaneRead(params) => return self.handle_pane_read(request.id, params),
            Method::PaneReportAgent(params) => {
                return self.handle_pane_report_agent(request.id, params);
            }
            Method::PaneReportAgentSession(params) => {
                return self.handle_pane_report_agent_session(request.id, params);
            }
            Method::PaneReportMetadata(params) => {
                return self.handle_pane_report_metadata(request.id, params);
            }
            Method::PaneReportHint(params) => {
                return self.handle_pane_report_hint(request.id, params);
            }
            Method::PaneClearAgentAuthority(params) => {
                return self.handle_pane_clear_agent_authority(request.id, params);
            }
            Method::PaneReleaseAgent(params) => {
                return self.handle_pane_release_agent(request.id, params);
            }
            Method::PaneSendText(params) => return self.handle_pane_send_text(request.id, params),
            Method::PaneSendInput(params) => {
                return self.handle_pane_send_input(request.id, params);
            }
            Method::PaneClearScrollback(target) => {
                return self.handle_pane_clear_scrollback(request.id, target)
            }
            Method::PaneScrollToBottom(target) => {
                return self.handle_pane_scroll_to_bottom(request.id, target);
            }
            Method::PaneRedraw(params) => return self.handle_pane_redraw(request.id, params),
            Method::PaneClose(params) => return self.handle_pane_close(request.id, params),
            Method::PaneRespawn(target) => {
                return self.handle_pane_respawn(request.id, target, false)
            }
            Method::PaneRespawnAgent(target) => {
                return self.handle_pane_respawn(request.id, target, true)
            }
            Method::PaneRespawnIfIdle(params) => {
                return self.handle_pane_respawn_if_idle(request.id, params)
            }
            Method::PaneCloseIfTerminal(params) => {
                return self.handle_pane_close_if_terminal(request.id, params)
            }
            Method::PaneSplitIfTerminal(params) => {
                return self.handle_pane_split_if_terminal(request.id, params)
            }
            Method::PaneRenameIfTerminal(params) => {
                return self.handle_pane_rename_if_terminal(request.id, params)
            }
            Method::PaneOrphanList(_) | Method::PaneOrphanAdopt(_) | Method::PaneOrphanEnd(_) => {
                return responses::encode_error(
                    request.id,
                    "invalid_request",
                    "pane.orphan requests are handled asynchronously by the app runtime",
                );
            }
            Method::PopupClose(_) => return self.handle_popup_close(request.id),
            Method::PopupCloseHidden(_) => return self.handle_popup_close_hidden(request.id),
            Method::PaneSendKeys(params) => return self.handle_pane_send_keys(request.id, params),
            Method::IntegrationList(_) => {
                return self.handle_integration_list(request.id);
            }
            Method::IntegrationInstall(params) => {
                return self.handle_integration_install(request.id, params);
            }
            Method::IntegrationUninstall(params) => {
                return self.handle_integration_uninstall(request.id, params);
            }
            Method::PluginLink(params) => {
                return self.handle_plugin_link(request.id, params);
            }
            Method::PluginList(params) => {
                return self.handle_plugin_list(request.id, params);
            }
            Method::PluginUnlink(params) => {
                return self.handle_plugin_unlink(request.id, params);
            }
            Method::PluginEnable(params) => {
                return self.handle_plugin_enable(request.id, params);
            }
            Method::PluginDisable(params) => {
                return self.handle_plugin_disable(request.id, params);
            }
            Method::PluginActionList(params) => {
                return self.handle_plugin_action_list(request.id, params);
            }
            Method::PluginActionInvoke(params) => {
                return self.handle_plugin_action_invoke(request.id, params);
            }
            Method::PluginLogList(params) => {
                return self.handle_plugin_log_list(request.id, params);
            }
            Method::PluginPaneOpen(params) => {
                return self.handle_plugin_pane_open(request.id, params);
            }
            Method::PluginPaneFocus(params) => {
                return self.handle_plugin_pane_focus(request.id, params);
            }
            Method::PluginPaneClose(params) => {
                return self.handle_plugin_pane_close(request.id, params);
            }
            Method::PluginPopupClose(params) => {
                return self.handle_plugin_popup_close(request.id, params);
            }
            _ => {
                return responses::encode_error(
                    request.id,
                    "not_implemented",
                    "method not implemented yet",
                );
            }
        };

        serde_json::to_string(&response).unwrap()
    }

    fn handle_notification_show(
        &mut self,
        id: String,
        params: crate::api::schema::NotificationShowParams,
    ) -> String {
        use crate::api::schema::NotificationShowReason;

        if self.api_notification_rate_limited(Instant::now()) {
            return responses::encode_success(
                id,
                notification_show_result(NotificationShowReason::RateLimited, None),
            );
        }
        let (toast, entry_id) = match self.log_note(&id, &params) {
            Ok(logged) => logged,
            Err(response) => return response,
        };
        let reason = match self.state.toast_config.delivery {
            crate::config::ToastDelivery::Off => NotificationShowReason::Disabled,
            crate::config::ToastDelivery::Herdr if self.state.toast.is_some() => {
                NotificationShowReason::Busy
            }
            crate::config::ToastDelivery::Herdr => {
                self.state.toast = Some(toast);
                self.sync_toast_deadline(None);
                NotificationShowReason::Shown
            }
            crate::config::ToastDelivery::Terminal | crate::config::ToastDelivery::System => {
                NotificationShowReason::NoForegroundClient
            }
        };
        responses::encode_success(id, notification_show_result(reason, Some(entry_id)))
    }

    /// Put a note of `notification.show` in the log, where whoever is away now
    /// still finds it. Returns it as shown, with the id of its entry; `Err` is
    /// the encoded refusal.
    pub(crate) fn log_note(
        &mut self,
        id: &str,
        params: &crate::api::schema::NotificationShowParams,
    ) -> Result<(crate::app::state::ToastNotification, u64), String> {
        let refuse =
            |code: &str, message: String| responses::encode_error(id.to_owned(), code, message);
        let title = sanitized_notification_text(&params.title, 80)
            .ok_or_else(|| refuse("invalid_params", "notification title is empty".to_owned()))?;
        let target = match params.pane_id.as_deref() {
            None => None,
            Some(pane_id) => {
                let (ws_idx, pane) = self
                    .parse_pane_id(pane_id)
                    .ok_or_else(|| refuse("pane_not_found", format!("pane {pane_id} not found")))?;
                Some(crate::app::state::ToastTarget {
                    workspace_id: self.state.workspaces[ws_idx].id.clone(),
                    pane_id: pane,
                })
            }
        };
        let toast = crate::app::state::ToastNotification {
            kind: ToastKind::UpdateInstalled,
            title,
            context: params
                .body
                .as_deref()
                .and_then(|body| sanitized_notification_text(body, 240))
                .unwrap_or_default(),
            position: params.position,
            target,
            anchor_pane: None,
        };
        let entry_id = self.state.notification_log.post_note(
            &toast,
            crate::app::state::Note {
                level: params
                    .level
                    .unwrap_or(crate::api::schema::NotificationLevel::Info),
                keep: params.keep,
                update: false,
            },
        );
        self.mark_api_notification_shown(Instant::now());
        self.emit_pending_notification_events();
        Ok((toast, entry_id))
    }

    pub(crate) fn api_notification_rate_limited(&self, now: Instant) -> bool {
        self.last_api_notification_at
            .is_some_and(|last| now.duration_since(last) < API_NOTIFICATION_RATE_LIMIT)
    }

    pub(crate) fn mark_api_notification_shown(&mut self, now: Instant) {
        self.last_api_notification_at = Some(now);
    }
}

/// Where a runtime's program runs in herdr-core: its session and address.
pub(super) fn core_location(
    runtime: &crate::terminal::TerminalRuntime,
) -> Option<(String, String)> {
    let link = runtime.core_terminal()?;
    Some((link.session, link.address))
}

pub(crate) fn notification_show_result(
    reason: crate::api::schema::NotificationShowReason,
    id: Option<u64>,
) -> crate::api::schema::ResponseResult {
    crate::api::schema::ResponseResult::NotificationShow {
        shown: matches!(reason, crate::api::schema::NotificationShowReason::Shown),
        reason,
        id,
    }
}

fn sanitized_notification_text(value: &str, max_chars: usize) -> Option<String> {
    let mut sanitized = String::new();
    let mut previous_space = false;
    for ch in value.chars() {
        let replacement = if ch == '\n' || ch == '\r' || ch == '\t' {
            Some(' ')
        } else if ch.is_control() {
            None
        } else {
            Some(ch)
        };
        let Some(ch) = replacement else {
            continue;
        };
        if ch.is_whitespace() {
            if previous_space {
                continue;
            }
            previous_space = true;
            sanitized.push(' ');
        } else {
            previous_space = false;
            sanitized.push(ch);
        }
        if sanitized.chars().count() >= max_chars {
            break;
        }
    }
    let sanitized = sanitized.trim().to_string();
    (!sanitized.is_empty()).then_some(sanitized)
}

fn agent_manifest_info(
    summary: crate::detect::manifest::AgentManifestSummary,
    update_status: &crate::detect::manifest_update::ManifestUpdateStatus,
) -> crate::api::schema::AgentManifestInfo {
    let remote = update_status.agent_status(summary.agent);
    crate::api::schema::AgentManifestInfo {
        agent: crate::detect::agent_label(summary.agent).to_string(),
        source: summary.active_source.label(),
        source_kind: summary.active_source.kind().to_string(),
        active_version: summary.active_version,
        cached_remote_version: summary.cached_remote_version,
        local_override_shadowing_remote: summary.local_override_shadowing_remote,
        remote_update_result: remote.as_ref().map(|status| status.last_result.clone()),
        remote_update_error: remote.as_ref().and_then(|status| status.last_error.clone()),
        remote_last_checked_unix: remote.and_then(|status| status.last_checked_unix),
        warning: summary.warning,
    }
}

#[cfg(test)]
pub(super) mod test_support {
    pub(crate) fn exiting_test_command() -> &'static str {
        #[cfg(windows)]
        {
            "C:\\Windows\\System32\\whoami.exe"
        }
        #[cfg(not(windows))]
        {
            "/usr/bin/true"
        }
    }

    pub(crate) fn shutdown_test_runtimes(app: &mut crate::app::App) {
        let runtimes: Vec<_> = app.terminal_runtimes.drain().collect();
        for (_terminal_id, runtime) in runtimes {
            runtime.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{Agent, AgentState};

    #[cfg(unix)]
    fn init_repo(path: &std::path::Path) {
        crate::test_git::run_git(path, &["init", "-q"]);
    }

    fn app_with_overlay(
        workspace: crate::workspace::Workspace,
        overlay_pane: crate::layout::PaneId,
        previous_focus: crate::layout::PaneId,
        previous_zoomed: bool,
    ) -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        app.state.active = Some(0);
        app.state.mode = Mode::Terminal;
        app.overlay_panes.insert(
            overlay_pane,
            OverlayPaneState {
                ws_idx: 0,
                tab_idx: 0,
                previous_focus,
                previous_zoomed,
                temp_files: Vec::new(),
            },
        );
        app
    }

    #[tokio::test]
    async fn manifest_activation_event_resets_matching_agent_detection_runtime() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("manifest-reset")];
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        app.state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .detected_agent = Some(Agent::Codex);
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let reset_notify = runtime.agent_detection_reset_notify_for_test();
        app.terminal_runtimes.insert(terminal_id, runtime);

        app.handle_internal_event(AppEvent::AgentDetectionManifestsUpdated {
            updated: Vec::new(),
            activated: vec![Agent::Codex],
            status: crate::detect::manifest_update::ManifestUpdateStatus::default(),
        });

        tokio::time::timeout(
            std::time::Duration::from_millis(50),
            reset_notify.notified(),
        )
        .await
        .expect("matching agent detection runtime should be reset");
    }

    #[test]
    fn product_announcement_dismiss_requires_current_identity() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.product_announcement = Some(crate::app::state::ProductAnnouncementState {
            version: "0.8.2".into(),
            id: "client-shell".into(),
            title: "Client shell".into(),
            body: "announcement".into(),
            scroll: 0,
            preview: true,
        });

        let stale = app.handle_api_request(crate::api::schema::Request {
            id: "stale".into(),
            method: crate::api::schema::Method::ProductAnnouncementDismiss(
                crate::api::schema::ProductAnnouncementDismissParams {
                    version: "0.8.2".into(),
                    id: "old".into(),
                },
            ),
        });
        let stale: serde_json::Value = serde_json::from_str(&stale).unwrap();
        assert_eq!(stale["error"]["code"], "stale_announcement");
        assert!(app.state.product_announcement.is_some());

        let dismissed = app.handle_api_request(crate::api::schema::Request {
            id: "dismiss".into(),
            method: crate::api::schema::Method::ProductAnnouncementDismiss(
                crate::api::schema::ProductAnnouncementDismissParams {
                    version: "0.8.2".into(),
                    id: "client-shell".into(),
                },
            ),
        });
        let dismissed: serde_json::Value = serde_json::from_str(&dismissed).unwrap();
        assert_eq!(dismissed["result"]["type"], "ok");
        assert!(app.state.product_announcement.is_none());
    }

    #[test]
    fn release_notes_dismiss_requires_current_version() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.latest_release_notes = Some(crate::release_notes::ReleaseNotes {
            version: "99.99.99".into(),
            body: "release notes".into(),
            preview: true,
        });

        let stale = app.handle_api_request(crate::api::schema::Request {
            id: "stale".into(),
            method: crate::api::schema::Method::ReleaseNotesDismiss(
                crate::api::schema::ReleaseNotesDismissParams {
                    version: "0.8.2".into(),
                },
            ),
        });
        let stale: serde_json::Value = serde_json::from_str(&stale).unwrap();
        assert_eq!(stale["error"]["code"], "stale_release_notes");

        let dismissed = app.handle_api_request(crate::api::schema::Request {
            id: "dismiss".into(),
            method: crate::api::schema::Method::ReleaseNotesDismiss(
                crate::api::schema::ReleaseNotesDismissParams {
                    version: "99.99.99".into(),
                },
            ),
        });
        let dismissed: serde_json::Value = serde_json::from_str(&dismissed).unwrap();
        assert_eq!(dismissed["result"]["type"], "ok");
        assert!(app.state.latest_release_notes.is_some());
    }

    #[tokio::test]
    async fn server_reload_agent_manifests_resets_detection_runtimes() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("manifest-reload")];
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        #[cfg(unix)]
        let (runtime, _detection_events) = {
            let mut runtime = runtime;
            runtime.test_process_pty_bytes(b"shell prompt");
            let events = runtime.test_start_basic_detection();
            runtime.test_wait_for_detection_reads(1).await;
            (runtime, events)
        };
        #[cfg(not(unix))]
        let reset_notify = runtime.agent_detection_reset_notify_for_test();
        app.terminal_runtimes.insert(terminal_id.clone(), runtime);

        let response = app.handle_api_request(crate::api::schema::Request {
            id: "reload_manifests".into(),
            method: crate::api::schema::Method::ServerReloadAgentManifests(
                crate::api::schema::EmptyParams::default(),
            ),
        });
        let response: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(response["result"]["type"], "agent_manifest_reload");
        assert!(!response["result"]["manifests"]
            .as_array()
            .unwrap()
            .is_empty());

        #[cfg(unix)]
        app.terminal_runtimes
            .get(&terminal_id)
            .unwrap()
            .test_wait_for_detection_reads(2)
            .await;
        #[cfg(not(unix))]
        tokio::time::timeout(
            std::time::Duration::from_millis(50),
            reset_notify.notified(),
        )
        .await
        .expect("manual manifest reload should reset detection runtimes");
    }

    #[tokio::test]
    async fn server_agent_manifests_reports_status_without_resetting_runtimes() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("manifest-status")];
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let reset_notify = runtime.agent_detection_reset_notify_for_test();
        app.terminal_runtimes.insert(terminal_id, runtime);

        let response = app.handle_api_request(crate::api::schema::Request {
            id: "manifest_status".into(),
            method: crate::api::schema::Method::ServerAgentManifests(
                crate::api::schema::EmptyParams::default(),
            ),
        });
        let response: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(response["result"]["type"], "agent_manifest_status");
        assert!(!response["result"]["manifests"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                reset_notify.notified(),
            )
            .await
            .is_err(),
            "status request should not reset detection runtimes"
        );
    }

    #[tokio::test]
    async fn agent_explain_evaluates_with_server_manifest_cache() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("agent-explain")];
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        app.state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .detected_agent = Some(Agent::Codex);
        let runtime = crate::terminal::TerminalRuntime::test_with_screen_bytes(
            80,
            24,
            b"press enter to confirm or esc to cancel",
        );
        app.terminal_runtimes.insert(terminal_id, runtime);
        let target = app.public_pane_id(0, pane_id).unwrap();

        let response = app.handle_api_request(crate::api::schema::Request {
            id: "agent_explain".into(),
            method: crate::api::schema::Method::AgentExplain(crate::api::schema::AgentTarget {
                target,
            }),
        });
        let response: serde_json::Value = serde_json::from_str(&response).unwrap();

        assert_eq!(response["result"]["type"], "agent_explain");
        assert_eq!(response["result"]["explain"]["state"], "blocked");
        assert_eq!(
            response["result"]["explain"]["matched_rule"]["id"],
            "live_strong_blocker"
        );
    }

    #[tokio::test]
    async fn agent_explain_rejects_hook_only_full_lifecycle_authority() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("agent-explain-omp")];
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        app.state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .set_hook_authority(
                "herdr:omp".to_string(),
                "omp".to_string(),
                AgentState::Working,
                None,
                Some(1),
            );
        let runtime = crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 24, b"");
        app.terminal_runtimes.insert(terminal_id, runtime);
        let target = app.public_pane_id(0, pane_id).unwrap();

        let response = app.handle_api_request(crate::api::schema::Request {
            id: "agent_explain_omp".into(),
            method: crate::api::schema::Method::AgentExplain(crate::api::schema::AgentTarget {
                target,
            }),
        });
        let response: serde_json::Value = serde_json::from_str(&response).unwrap();

        assert_eq!(response["error"]["code"], "agent_not_found");
    }

    #[tokio::test]
    async fn pane_process_info_returns_response_for_existing_pane() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("process-info")];
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        app.terminal_runtimes.insert(terminal_id, runtime);
        let target = app.public_pane_id(0, pane_id).unwrap();

        let response = app.handle_api_request(crate::api::schema::Request {
            id: "process_info".into(),
            method: crate::api::schema::Method::PaneProcessInfo(
                crate::api::schema::PaneProcessInfoParams {
                    pane_id: Some(target.clone()),
                },
            ),
        });
        let response: serde_json::Value = serde_json::from_str(&response).unwrap();

        assert_eq!(response["result"]["type"], "pane_process_info");
        assert_eq!(response["result"]["process_info"]["pane_id"], target);
        // No process to inspect: never claimed to be at a prompt.
        assert_eq!(response["result"]["process_info"]["shell_at_prompt"], false);
        // A test terminal has seen no OSC 133 marks: unknown, so absent.
        assert!(response["result"]["process_info"]
            .get("line_empty")
            .is_none());
        assert!(response["result"]["process_info"]
            .get("nested_foreground_processes")
            .is_none());
    }

    #[test]
    fn client_window_title_api_reports_no_foreground_client_in_app_mode() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );

        let set = app.handle_api_request(crate::api::schema::Request {
            id: "title_set".into(),
            method: crate::api::schema::Method::ClientWindowTitleSet(
                crate::api::schema::ClientWindowTitleSetParams {
                    title: "plugin review".into(),
                },
            ),
        });
        let set: serde_json::Value = serde_json::from_str(&set).unwrap();
        assert_eq!(set["result"]["type"], "client_window_title");
        assert_eq!(set["result"]["changed"], false);
        assert_eq!(set["result"]["reason"], "no_foreground_client");

        let clear = app.handle_api_request(crate::api::schema::Request {
            id: "title_clear".into(),
            method: crate::api::schema::Method::ClientWindowTitleClear(
                crate::api::schema::EmptyParams::default(),
            ),
        });
        let clear: serde_json::Value = serde_json::from_str(&clear).unwrap();
        assert_eq!(clear["result"]["type"], "client_window_title");
        assert_eq!(clear["result"]["reason"], "no_foreground_client");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn herdr_toast_context_uses_live_root_runtime_cwd_label() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );

        let mut workspace = crate::workspace::Workspace::test_new("stale");
        workspace.custom_name = None;
        let root = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(root).cloned().unwrap();
        let temp_root = std::env::temp_dir().join(format!(
            "herdr-toast-context-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let stale_cwd = temp_root.join("__herdr_original__");
        let live_cwd = temp_root.join("__herdr_projects__");
        std::fs::create_dir_all(&stale_cwd).unwrap();
        std::fs::create_dir_all(&live_cwd).unwrap();
        init_repo(&stale_cwd);
        init_repo(&live_cwd);

        workspace.identity_cwd = stale_cwd.clone();
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        app.state.terminals.get_mut(&terminal_id).unwrap().cwd = stale_cwd;
        app.state.active = None;
        app.state.selected = 0;
        app.state.mode = Mode::Terminal;
        app.state.toast_config.delivery = crate::config::ToastDelivery::Herdr;
        app.state.toast_config.delay_seconds = 0;

        let (events, _) = tokio::sync::mpsc::channel(4);
        let runtime = crate::terminal::TerminalRuntime::spawn(
            root,
            24,
            80,
            live_cwd.clone(),
            0,
            crate::terminal_theme::TerminalTheme::default(),
            None,
            crate::pane::PaneShellConfig::new("/bin/sh", crate::config::ShellModeConfig::NonLogin),
            &crate::pane::PaneLaunchEnv::default(),
            crate::pane::RuntimeChoice::Preferred,
            events,
            std::sync::Arc::new(tokio::sync::Notify::new()),
            std::sync::Arc::new(crate::render_signal::RenderSignal::new()),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while runtime.cwd() != Some(live_cwd.clone()) && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        app.terminal_runtimes.insert(terminal_id, runtime);

        app.handle_internal_event(AppEvent::StateChanged {
            pane_id: root,
            agent: Some(Agent::Codex),
            state: AgentState::Working,
            visible_blocker: false,
            visible_working: false,
            background_work: false,
            blocked_reason: None,
            process_exited: false,
            observed_at: std::time::Instant::now(),
        });
        app.handle_internal_event(AppEvent::StateChanged {
            pane_id: root,
            agent: Some(Agent::Codex),
            state: AgentState::Idle,
            visible_blocker: false,
            visible_working: false,
            background_work: false,
            blocked_reason: None,
            process_exited: false,
            observed_at: std::time::Instant::now(),
        });

        assert_eq!(
            app.state.toast.as_ref().map(|toast| toast.context.as_str()),
            Some("__herdr_projects__ · 1")
        );

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
        let _ = std::fs::remove_dir_all(temp_root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delayed_herdr_toast_context_uses_live_root_runtime_cwd_label() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );

        let mut workspace = crate::workspace::Workspace::test_new("stale");
        workspace.custom_name = None;
        let root = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(root).cloned().unwrap();
        let temp_root = std::env::temp_dir().join(format!(
            "herdr-delayed-toast-context-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let stale_cwd = temp_root.join("__herdr_original__");
        let live_cwd = temp_root.join("__herdr_projects__");
        std::fs::create_dir_all(&stale_cwd).unwrap();
        std::fs::create_dir_all(&live_cwd).unwrap();
        init_repo(&stale_cwd);
        init_repo(&live_cwd);

        workspace.identity_cwd = stale_cwd.clone();
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        app.state.terminals.get_mut(&terminal_id).unwrap().cwd = stale_cwd;
        app.state.active = None;
        app.state.selected = 0;
        app.state.mode = Mode::Terminal;
        app.state.toast_config.delivery = crate::config::ToastDelivery::Herdr;
        app.state.toast_config.delay_seconds = 1;

        let (events, _) = tokio::sync::mpsc::channel(4);
        let runtime = crate::terminal::TerminalRuntime::spawn(
            root,
            24,
            80,
            live_cwd.clone(),
            0,
            crate::terminal_theme::TerminalTheme::default(),
            None,
            crate::pane::PaneShellConfig::new("/bin/sh", crate::config::ShellModeConfig::NonLogin),
            &crate::pane::PaneLaunchEnv::default(),
            crate::pane::RuntimeChoice::Preferred,
            events,
            std::sync::Arc::new(tokio::sync::Notify::new()),
            std::sync::Arc::new(crate::render_signal::RenderSignal::new()),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while runtime.cwd() != Some(live_cwd.clone()) && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        app.terminal_runtimes.insert(terminal_id, runtime);

        app.handle_internal_event(AppEvent::StateChanged {
            pane_id: root,
            agent: Some(Agent::Codex),
            state: AgentState::Working,
            visible_blocker: false,
            visible_working: false,
            background_work: false,
            blocked_reason: None,
            process_exited: false,
            observed_at: std::time::Instant::now(),
        });
        app.handle_internal_event(AppEvent::StateChanged {
            pane_id: root,
            agent: Some(Agent::Codex),
            state: AgentState::Idle,
            visible_blocker: false,
            visible_working: false,
            background_work: false,
            blocked_reason: None,
            process_exited: false,
            observed_at: std::time::Instant::now(),
        });

        let notification_deadline = app
            .state
            .next_pending_agent_notification_deadline()
            .expect("pending notification deadline");
        let mut deliveries = app
            .state
            .drain_due_agent_notifications(notification_deadline);
        app.refresh_agent_notification_delivery_contexts(&mut deliveries);
        assert_eq!(
            deliveries
                .first()
                .and_then(|delivery| delivery.toast.as_ref())
                .map(|toast| toast.context.as_str()),
            Some("__herdr_projects__ · 1")
        );

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
        let _ = std::fs::remove_dir_all(temp_root);
    }

    #[test]
    fn overlay_exit_preserves_focus_changed_before_exit() {
        let mut workspace = crate::workspace::Workspace::test_new("overlay");
        let previous_focus = workspace.tabs[0].root_pane;
        let overlay_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
        workspace.tabs[0].zoomed = true;
        let new_tab = workspace.test_add_tab(Some("new"));
        workspace.switch_tab(new_tab);
        let mut app = app_with_overlay(workspace, overlay_pane, previous_focus, true);

        app.handle_internal_event(AppEvent::PaneDied {
            pane_id: overlay_pane,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });

        let overlay_tab = &app.state.workspaces[0].tabs[0];
        assert_eq!(app.state.workspaces[0].active_tab, new_tab);
        assert_eq!(overlay_tab.layout.focused(), previous_focus);
        assert!(overlay_tab.zoomed);
        assert!(app.overlay_panes.is_empty());
    }

    #[test]
    fn pane_exit_emits_layout_updated_when_tab_survives() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            event_hub.clone(),
        );
        let mut workspace = crate::workspace::Workspace::test_new("pane-exit-layout");
        let dead_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        let tab_id = app.public_tab_id(0, 0).unwrap();

        app.handle_internal_event(AppEvent::PaneDied {
            pane_id: dead_pane,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });

        let events = event_hub.events_after(0);
        let pane_exited = events
            .iter()
            .position(|(_, event)| event.event == crate::api::schema::EventKind::PaneExited)
            .expect("pane.exited should be emitted");
        let layout_updated = events
            .iter()
            .position(|(_, event)| event.event == crate::api::schema::EventKind::LayoutUpdated)
            .expect("layout.updated should be emitted");
        assert!(pane_exited < layout_updated);
        assert!(matches!(
            &events[layout_updated].1.data,
            crate::api::schema::EventData::LayoutUpdated { layout }
                if layout.tab_id == tab_id && layout.panes.len() == 1
        ));
    }

    #[test]
    fn idle_agent_exit_emits_release_event_without_a_state_change() {
        for agent_name in [None, Some("reviewer")] {
            let event_hub = crate::api::EventHub::default();
            let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
            let mut app = App::new(
                &crate::config::Config::default(),
                crate::app::AppPolicy::TEST,
                None,
                api_rx,
                event_hub.clone(),
            );
            let workspace = crate::workspace::Workspace::test_new("idle-agent-exit");
            let pane_id = workspace.tabs[0].root_pane;
            let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
            app.state.workspaces = vec![workspace];
            app.state.ensure_test_terminals();
            let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
            terminal.set_detected_state(Some(Agent::Pi), AgentState::Idle);
            if let Some(agent_name) = agent_name {
                terminal.set_agent_name(agent_name.into());
            }

            app.handle_internal_event(AppEvent::StateChanged {
                pane_id,
                agent: Some(Agent::Pi),
                state: AgentState::Idle,
                visible_blocker: false,
                visible_working: false,
                background_work: false,
                blocked_reason: None,
                process_exited: true,
                observed_at: std::time::Instant::now(),
            });

            // The release event is this test's subject; the name outliving the
            // observation is pinned by
            // `a_process_exit_observation_alone_does_not_free_the_name`.
            assert_eq!(
                app.state.terminals[&terminal_id].agent_name.as_deref(),
                agent_name
            );
            assert!(event_hub.events_after(0).iter().any(|(_, event)| matches!(
                &event.data,
                crate::api::schema::EventData::PaneAgentDetected {
                    released: true,
                    final_status: Some(crate::api::schema::AgentStatus::Idle),
                    ..
                }
            )));
        }
    }

    #[test]
    fn process_exit_releases_a_newer_hook_owned_agent() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            event_hub.clone(),
        );
        let workspace = crate::workspace::Workspace::test_new("stale-agent-exit");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        let observed_at = std::time::Instant::now();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_detected_state(Some(Agent::Codex), AgentState::Working);
        terminal
            .set_hook_authority_at(
                "herdr:codex".into(),
                "codex".into(),
                AgentState::Working,
                None,
                None,
                Some(1),
                observed_at + std::time::Duration::from_secs(1),
            )
            .unwrap();
        terminal.set_agent_name("reviewer".into());

        app.handle_internal_event(AppEvent::StateChanged {
            pane_id,
            agent: Some(Agent::Codex),
            state: AgentState::Idle,
            visible_blocker: false,
            visible_working: false,
            background_work: false,
            blocked_reason: None,
            process_exited: true,
            observed_at,
        });

        let terminal = &app.state.terminals[&terminal_id];
        assert_eq!(terminal.state, AgentState::Idle);
        // Releasing the registration does not free the name yet; a wrong
        // observation must not cost a live agent the handle its owner gave it.
        assert_eq!(terminal.agent_name.as_deref(), Some("reviewer"));
        assert!(event_hub.events_after(0).iter().any(|(_, event)| matches!(
            event.data,
            crate::api::schema::EventData::PaneAgentDetected { released: true, .. }
        )));
    }

    #[test]
    fn overlay_exit_layout_updated_uses_restored_zoom_state() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            event_hub.clone(),
        );
        let mut workspace = crate::workspace::Workspace::test_new("overlay-layout");
        let previous_focus = workspace.tabs[0].root_pane;
        let overlay_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
        workspace.tabs[0].layout.focus_pane(previous_focus);
        workspace.tabs[0].zoomed = true;
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        app.state.active = Some(0);
        app.state.mode = Mode::Terminal;
        let tab_id = app.public_tab_id(0, 0).unwrap();
        app.overlay_panes.insert(
            overlay_pane,
            OverlayPaneState {
                ws_idx: 0,
                tab_idx: 0,
                previous_focus,
                previous_zoomed: false,
                temp_files: Vec::new(),
            },
        );

        app.handle_internal_event(AppEvent::PaneDied {
            pane_id: overlay_pane,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });

        let events = event_hub.events_after(0);
        let layout_updated = events
            .iter()
            .rposition(|(_, event)| event.event == crate::api::schema::EventKind::LayoutUpdated)
            .expect("layout.updated should be emitted");
        assert!(matches!(
            &events[layout_updated].1.data,
            crate::api::schema::EventData::LayoutUpdated { layout }
                if layout.tab_id == tab_id && layout.zoomed
        ));
    }

    #[test]
    fn overlay_exit_preserves_same_tab_focus_changed_before_exit() {
        let mut workspace = crate::workspace::Workspace::test_new("overlay");
        let previous_focus = workspace.tabs[0].root_pane;
        let overlay_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
        workspace.tabs[0].layout.focus_pane(previous_focus);
        workspace.tabs[0].zoomed = true;
        let mut app = app_with_overlay(workspace, overlay_pane, previous_focus, false);

        app.handle_internal_event(AppEvent::PaneDied {
            pane_id: overlay_pane,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });

        let tab = &app.state.workspaces[0].tabs[0];
        assert_eq!(app.state.workspaces[0].active_tab, 0);
        assert_eq!(tab.layout.focused(), previous_focus);
        assert!(tab.zoomed);
        assert!(app.overlay_panes.is_empty());
    }

    #[test]
    fn overlay_exit_restores_previous_focus_when_overlay_still_focused() {
        let mut workspace = crate::workspace::Workspace::test_new("overlay");
        let previous_focus = workspace.tabs[0].root_pane;
        let overlay_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
        workspace.tabs[0].zoomed = true;
        let mut app = app_with_overlay(workspace, overlay_pane, previous_focus, false);

        app.handle_internal_event(AppEvent::PaneDied {
            pane_id: overlay_pane,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });

        let tab = &app.state.workspaces[0].tabs[0];
        assert_eq!(app.state.workspaces[0].active_tab, 0);
        assert_eq!(tab.layout.focused(), previous_focus);
        assert!(!tab.zoomed);
        assert!(app.overlay_panes.is_empty());
    }

    #[tokio::test]
    async fn pane_died_respawns_shell_and_clears_restored_agent_session() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let workspace = crate::workspace::Workspace::test_new("restored");
        app.state.default_shell = test_support::exiting_test_command().into();
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        let terminal = app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist");
        terminal.respawn_shell_on_exit = true;
        terminal.set_agent_name("codex".into());
        terminal.set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
            source: "herdr:codex".into(),
            agent: "codex".into(),
            session_ref: crate::agent_resume::AgentSessionRef::id("codex-session")
                .expect("test session id should be valid"),
        });

        app.handle_internal_event(AppEvent::PaneDied {
            pane_id,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });

        assert!(
            app.find_pane(pane_id).is_some(),
            "respawnable agent pane should stay attached after the agent process exits"
        );
        let terminal = app
            .state
            .terminals
            .get(&terminal_id)
            .expect("terminal should survive respawn");
        assert!(!terminal.respawn_shell_on_exit);
        assert!(terminal.persisted_agent_session.is_none());
        assert!(terminal.agent_name.is_none());

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    fn app_with_single_pane_workspace() -> (App, crate::layout::PaneId, crate::terminal::TerminalId)
    {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let workspace = crate::workspace::Workspace::test_new("respawn");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace
            .terminal_id(pane_id)
            .cloned()
            .expect("test pane should have a terminal");
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.ensure_test_terminals();
        (app, pane_id, terminal_id)
    }

    fn shutdown_test_runtimes(app: &mut App) {
        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    /// The resume command herdr would type for this pane, made harmless: the
    /// command name is not a real program, so the shell only reports it.
    #[cfg(unix)]
    fn give_pane_a_resumable_agent(app: &mut App, terminal_id: &crate::terminal::TerminalId) {
        let terminal = app
            .state
            .terminals
            .get_mut(terminal_id)
            .expect("test terminal should exist");
        let _ = terminal.set_detected_state_with_screen_signals_at(
            Some(crate::detect::Agent::Claude),
            crate::detect::AgentState::Working,
            false,
            false,
            false,
            false,
            Instant::now(),
        );
        terminal.restore_reported_resume(crate::agent_resume::ReportedAgentResume {
            source: "herdr-test".into(),
            agent: "claude".into(),
            argv: vec![
                "herdr-respawn-resume-238".into(),
                "--resume".into(),
                "sid-238".into(),
            ],
        });
        terminal.set_manual_label("keep me".into());
        terminal
            .add_todo(
                "unfinished",
                crate::terminal::todo::TodoPriority::Normal,
                None,
                100,
            )
            .expect("todo should be added");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn respawn_pane_agent_types_the_agent_s_resume_command_and_keeps_its_records() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        // `cat` as the pane's shell: the typed command is echoed on the
        // screen and run by nothing, and no shell history records it.
        app.state.default_shell = "/bin/cat".into();
        give_pane_a_resumable_agent(&mut app, &terminal_id);

        assert_eq!(app.respawn_pane_agent(pane_id).as_deref(), Some("claude"));

        let runtime = app
            .terminal_runtimes
            .get(&terminal_id)
            .expect("the resume should have started a shell in the pane");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut screen = String::new();
        while Instant::now() < deadline {
            screen = runtime.visible_text();
            if screen.contains("herdr-respawn-resume-238 --resume sid-238") {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            screen.contains("herdr-respawn-resume-238 --resume sid-238"),
            "the shell should have been given the agent's resume command, got: {screen}"
        );
        assert_eq!(
            app.state
                .workspaces
                .first()
                .and_then(|ws| ws.terminal_id(pane_id)),
            Some(&terminal_id),
            "pane should keep its terminal id"
        );
        let terminal = app
            .state
            .terminals
            .get(&terminal_id)
            .expect("terminal should survive the respawn");
        assert!(terminal.pending_agent_resume_plan.is_none());
        assert_eq!(terminal.manual_label.as_deref(), Some("keep me"));
        assert_eq!(terminal.outstanding_todo_count(), 1);
        assert_eq!(
            terminal.reported_resume().map(|resume| resume.argv.clone()),
            Some(vec![
                "herdr-respawn-resume-238".to_string(),
                "--resume".to_string(),
                "sid-238".to_string(),
            ]),
            "the agent's records stay, so a later restore resumes it too"
        );

        shutdown_test_runtimes(&mut app);
    }

    #[cfg(unix)]
    fn runs(pid: u32) -> bool {
        // One that ended and that nobody waited for yet is a `Z`.
        let state = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .expect("ps");
        let state = String::from_utf8_lossy(&state.stdout).trim().to_owned();
        !state.is_empty() && !state.starts_with('Z')
    }

    /// A pane whose agent ends only some time after it is told to. Its pid.
    #[cfg(unix)]
    fn run_a_slow_old_agent(app: &mut App, pane_id: crate::layout::PaneId) -> u32 {
        let (_, pane) = app.find_pane(pane_id).expect("pane");
        let terminal_id = pane.attached_terminal_id.clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).expect("terminal");
        let slow = "trap 'sleep 0.1; exit' HUP TERM; echo up; while :; do sleep 0.02; done";
        terminal.launch_argv = Some(["/bin/sh", "-c", slow].map(String::from).to_vec());
        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::LaunchArgv));
        let runtime = app.terminal_runtimes.get(&terminal_id).expect("runtime");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !runtime.visible_text().contains("up") {
            assert!(Instant::now() < deadline, "the old agent did not start");
            std::thread::sleep(Duration::from_millis(5));
        }
        let pid = runtime.child_pid().expect("pid");
        give_pane_a_resumable_agent(app, &terminal_id);
        pid
    }

    /// Fork issue 669: two agents would hold one session. The loop goes on
    /// while the old one ends, and only the answer waits for the new one.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_respawned_agent_starts_only_after_its_old_self_ended() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        app.state.default_shell = "/bin/cat".into();
        app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 80, 24);
        let old = run_a_slow_old_agent(&mut app, pane_id);
        app.pane_closes.all().wait_for_all();
        let before = app.pane_closes.mark();

        assert_eq!(app.respawn_pane_agent(pane_id).as_deref(), Some("claude"));
        assert!(runs(old), "the loop did not wait for its end");

        // Nobody starts another one meanwhile.
        assert_eq!(app.respawn_pane_agent(pane_id), None);
        assert!(!app.respawn_pane_runtime(pane_id, RespawnTarget::Shell));
        assert!(respawn_resume(&mut app, pane_id, true).contains("pane_resuming"));
        app.start_pending_agent_resumes(Instant::now() + Duration::from_secs(60), true);
        assert!(!app.start_pending_agent_resume_for_terminal(&terminal_id, 24, 80, true));
        assert!(app.terminal_runtimes.get(&terminal_id).is_none());

        // It is gone: a handoff need not wait, but the answer does.
        app.pane_closes.all().wait_for_all();
        assert!(!runs(old));
        assert_eq!(app.pane_closes.since(&before).wait(Duration::ZERO), 1);

        let deadline = Instant::now() + Duration::from_secs(10);
        while app.terminal_runtimes.get(&terminal_id).is_none() {
            assert!(Instant::now() < deadline, "the agent did not start again");
            app.drain_internal_events();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(app.pane_closes.since(&before).wait(Duration::ZERO), 0);
        assert!(app.find_pane(pane_id).is_some());
        assert!(!app.pane_resume_launching(pane_id));
        assert!(app.state.terminals[&terminal_id]
            .pending_agent_resume_plan
            .is_none());
        shutdown_test_runtimes(&mut app);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_pane_closed_while_its_old_agent_ends_starts_nothing() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        app.state.default_shell = "/bin/cat".into();
        let old = run_a_slow_old_agent(&mut app, pane_id);
        let before = app.pane_closes.mark();
        assert!(app.respawn_pane_agent(pane_id).is_some());
        app.state.workspaces.clear();
        app.state.terminals.remove(&terminal_id);
        app.pane_closes.all().wait_for_all();
        assert!(!runs(old));
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.pane_closes.since(&before).wait(Duration::ZERO) > 0 {
            assert!(Instant::now() < deadline, "the call is never answered");
            app.drain_internal_events();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(app.terminal_runtimes.get(&terminal_id).is_none());
    }

    /// Fork issue 669: the replaced program of a shell or a command, too.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_respawn_ends_the_replaced_program_beside_the_loop() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        app.state.default_shell = "/bin/cat".into();
        let old = run_a_slow_old_agent(&mut app, pane_id);
        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::Shell));
        assert!(runs(old), "the loop did not wait for its end");
        let new = app.terminal_runtimes.get(&terminal_id).expect("runtime");
        assert!(new.child_pid().is_some_and(|new| new != old));
        app.pane_closes.all().wait_for_all();
        assert!(!runs(old));
        app.drain_internal_events();
        assert!(app.find_pane(pane_id).is_some());
        shutdown_test_runtimes(&mut app);
    }

    /// Two panes in one tab that both record the agent session `sid-426`,
    /// in the same directory so a restore would key them alike. Returns the
    /// app, the first pane and the second pane, with their terminals.
    fn app_with_two_panes_on_one_session() -> (
        App,
        (crate::layout::PaneId, crate::terminal::TerminalId),
        (crate::layout::PaneId, crate::terminal::TerminalId),
    ) {
        let (mut app, first, first_terminal) = app_with_single_pane_workspace();
        let second = app.state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
        app.state.ensure_test_terminals();
        let second_terminal = app.state.workspaces[0]
            .terminal_id(second)
            .cloned()
            .expect("split pane should have a terminal");
        for terminal_id in [&first_terminal, &second_terminal] {
            let terminal = app
                .state
                .terminals
                .get_mut(terminal_id)
                .expect("test terminal should exist");
            terminal.cwd = std::path::PathBuf::from("/herdr-test-426");
            terminal.restore_reported_resume(crate::agent_resume::ReportedAgentResume {
                source: "herdr-test".into(),
                agent: "claude".into(),
                argv: vec![
                    "herdr-respawn-resume-426".into(),
                    "--resume".into(),
                    "sid-426".into(),
                ],
            });
        }
        (app, (first, first_terminal), (second, second_terminal))
    }

    fn respawn_resume(app: &mut App, pane_id: crate::layout::PaneId, force: bool) -> String {
        app.handle_pane_respawn(
            "req".into(),
            crate::api::schema::PaneRespawnParams {
                pane_id: app.public_pane_id(0, pane_id).expect("public pane id"),
                force,
            },
            true,
        )
    }

    fn run_claude_in(app: &mut App, terminal_id: &crate::terminal::TerminalId) {
        let _ = app
            .state
            .terminals
            .get_mut(terminal_id)
            .expect("test terminal should exist")
            .set_detected_state_with_screen_signals_at(
                Some(crate::detect::Agent::Claude),
                crate::detect::AgentState::Working,
                false,
                false,
                false,
                false,
                Instant::now(),
            );
    }

    // Fork issue 426: the refusal comes from the guard in `handle_pane_respawn`.
    #[tokio::test]
    async fn resume_is_refused_while_another_pane_runs_the_session() {
        let (mut app, (first, first_terminal), (second, second_terminal)) =
            app_with_two_panes_on_one_session();
        run_claude_in(&mut app, &first_terminal);
        let first_public = app.public_pane_id(0, first).expect("public pane id");

        let response = respawn_resume(&mut app, second, false);

        let error: crate::api::schema::ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "agent_session_held");
        assert!(
            error
                .error
                .message
                .contains(&format!("pane {first_public} runs it")),
            "the refusal names the other pane: {}",
            error.error.message
        );
        assert!(app.terminal_runtimes.get(&second_terminal).is_none());
        assert!(app.state.terminals[&second_terminal]
            .pending_agent_resume_plan
            .is_none());
    }

    // Fork issue 426: the same guard, for a pane that holds the session suspended.
    #[tokio::test]
    async fn resume_is_refused_while_a_suspended_pane_holds_the_session() {
        let (mut app, (first, first_terminal), (second, second_terminal)) =
            app_with_two_panes_on_one_session();
        app.state
            .terminals
            .get_mut(&first_terminal)
            .expect("test terminal should exist")
            .suspend(
                Instant::now(),
                crate::terminal::state::Suspension::new(
                    crate::platform::SuspendCause::PaneJobEnded,
                ),
            );
        let first_public = app.public_pane_id(0, first).expect("public pane id");

        let response = respawn_resume(&mut app, second, false);

        let error: crate::api::schema::ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "agent_session_held");
        assert!(
            error
                .error
                .message
                .contains(&format!("pane {first_public} holds it suspended")),
            "the refusal names the suspended pane: {}",
            error.error.message
        );
        assert!(app.terminal_runtimes.get(&second_terminal).is_none());
        assert!(app.state.terminals[&second_terminal]
            .pending_agent_resume_plan
            .is_none());
        // A suspended pane resuming itself does not count its own kind.
        assert_eq!(app.agent_session_holder(first, false), None);
    }

    #[tokio::test]
    async fn a_pane_that_no_longer_runs_the_session_does_not_hold_it() {
        let (app, (_, _), (second, _)) = app_with_two_panes_on_one_session();

        // The first pane records the session but its agent is gone and it is
        // not suspended: nothing runs it.
        assert_eq!(app.agent_session_holder(second, true), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_forced_resume_starts_even_while_another_pane_runs_the_session() {
        let (mut app, (_, first_terminal), (second, second_terminal)) =
            app_with_two_panes_on_one_session();
        app.state.default_shell = "/bin/cat".into();
        // A resume into a directory that is gone settles with a restore error
        // and starts nothing, so this one needs a real directory.
        for terminal in [&first_terminal, &second_terminal] {
            app.state
                .terminals
                .get_mut(terminal)
                .expect("test terminal should exist")
                .cwd = std::env::temp_dir();
        }
        run_claude_in(&mut app, &first_terminal);

        let response = respawn_resume(&mut app, second, true);

        assert!(
            !response.contains("agent_session_held"),
            "force resumes it anyway: {response}"
        );
        // The resume starts at once when the pane has a screen size, else
        // waits as a pending resume; either way it went ahead.
        let pending = app
            .state
            .terminals
            .get(&second_terminal)
            .is_some_and(|terminal| terminal.pending_agent_resume_plan.is_some());
        assert!(
            app.terminal_runtimes.get(&second_terminal).is_some() || pending,
            "the forced resume started the pane or queued its start"
        );
        shutdown_test_runtimes(&mut app);
    }

    #[tokio::test]
    async fn respawn_pane_agent_leaves_a_pane_without_an_agent_session_alone() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();

        assert!(app.pane_agent_resume_plan(pane_id).is_none());
        assert_eq!(app.respawn_pane_agent(pane_id), None);
        assert!(
            app.terminal_runtimes.get(&terminal_id).is_none(),
            "nothing should have been started"
        );

        let response = app.handle_pane_respawn(
            "req".into(),
            crate::api::schema::PaneRespawnParams {
                pane_id: app.public_pane_id(0, pane_id).expect("public pane id"),
                force: true,
            },
            true,
        );
        assert!(
            response.contains("\"no_agent_session\""),
            "a forced resume of a pane with no agent session is refused: {response}"
        );
        assert!(app.terminal_runtimes.get(&terminal_id).is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn respawn_pane_runtime_reruns_the_recorded_launch_argv() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        let marker = std::env::temp_dir().join(format!(
            "herdr-respawn-argv-{}-{}",
            std::process::id(),
            pane_id.raw()
        ));
        let _ = std::fs::remove_file(&marker);
        let argv = vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            format!("printf ok > {}; sleep 30", marker.display()),
        ];

        let terminal = app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist");
        terminal.launch_argv = Some(argv.clone());
        terminal.set_manual_label("keep me".into());
        terminal
            .add_todo(
                "unfinished",
                crate::terminal::todo::TodoPriority::Normal,
                None,
                100,
            )
            .expect("todo should be added");

        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::LaunchArgv));

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && !marker.exists() {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            marker.exists(),
            "respawned pane should have re-run its recorded launch argv"
        );
        let _ = std::fs::remove_file(&marker);

        assert!(app.find_pane(pane_id).is_some(), "pane should survive");
        assert_eq!(
            app.state
                .workspaces
                .first()
                .and_then(|ws| ws.terminal_id(pane_id)),
            Some(&terminal_id),
            "pane should keep its terminal id"
        );
        let terminal = app
            .state
            .terminals
            .get(&terminal_id)
            .expect("terminal should survive the respawn");
        assert_eq!(
            terminal.launch_argv.as_ref(),
            Some(&argv),
            "the launch argv must survive so a second respawn re-runs it too"
        );
        assert_eq!(terminal.manual_label.as_deref(), Some("keep me"));
        assert_eq!(terminal.outstanding_todo_count(), 1);

        shutdown_test_runtimes(&mut app);
    }

    #[tokio::test]
    async fn respawn_pane_runtime_falls_back_to_a_shell_without_launch_argv() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        assert!(app
            .state
            .terminals
            .get(&terminal_id)
            .is_some_and(|terminal| terminal.launch_argv.is_none()));

        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::LaunchArgv));

        assert!(
            app.terminal_runtimes
                .get(&terminal_id)
                .and_then(|runtime| runtime.child_pid())
                .is_some(),
            "a shell pane should come back with a live child"
        );
        assert!(app
            .state
            .terminals
            .get(&terminal_id)
            .is_some_and(|terminal| terminal.launch_argv.is_none()));

        shutdown_test_runtimes(&mut app);
    }

    #[tokio::test]
    async fn respawn_pane_runtime_clears_agent_runtime_identity() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        let terminal = app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist");
        terminal.set_agent_name("codex".into());
        terminal.set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
            source: "herdr:codex".into(),
            agent: "codex".into(),
            session_ref: crate::agent_resume::AgentSessionRef::id("codex-session")
                .expect("test session id should be valid"),
        });

        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::LaunchArgv));

        let terminal = app
            .state
            .terminals
            .get(&terminal_id)
            .expect("terminal should survive the respawn");
        assert!(terminal.agent_name.is_none());
        assert!(terminal.persisted_agent_session.is_none());

        shutdown_test_runtimes(&mut app);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn respawn_restarts_in_the_pane_s_current_directory() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        let moved_to = std::env::temp_dir()
            .join(format!("herdr-respawn-cwd-{}", std::process::id()))
            .join("deeper");
        std::fs::create_dir_all(&moved_to).expect("test directory should be creatable");
        let moved_to =
            std::fs::canonicalize(&moved_to).expect("test directory should canonicalize");
        let marker = moved_to.join("pwd");
        // `pwd > marker` creates the file before it writes, so `exists()` can
        // be true while the file is still empty (fork issue 115): wait for the
        // finished line instead.
        fn marker_written(marker: &std::path::Path) -> bool {
            std::fs::read_to_string(marker).is_ok_and(|text| text.ends_with('\n'))
        }

        // A shell that has been `cd`-ed away from its launch directory without
        // reporting it, which is what leaves `terminal.cwd` stale.
        let terminal = app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist");
        terminal.cwd = std::path::PathBuf::from("/");
        terminal.launch_argv = Some(vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            format!(
                "cd {}; pwd > {}; sleep 30",
                moved_to.display(),
                marker.display()
            ),
        ]);
        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::LaunchArgv));

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && !marker_written(&marker) {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            marker_written(&marker),
            "the first respawn should have started"
        );

        // The second respawn must land in the directory the pane is in now,
        // not the stale launch directory.
        let _ = std::fs::remove_file(&marker);
        let terminal = app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist");
        terminal.launch_argv = Some(vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            format!("pwd > {}; sleep 30", marker.display()),
        ]);
        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::LaunchArgv));

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && !marker_written(&marker) {
            std::thread::sleep(Duration::from_millis(25));
        }
        let reported = std::fs::read_to_string(&marker).unwrap_or_default();
        assert_eq!(
            reported.trim(),
            moved_to.to_string_lossy(),
            "the respawn must restart where the pane actually is"
        );
        assert_eq!(
            app.state
                .terminals
                .get(&terminal_id)
                .map(|terminal| terminal.cwd.clone()),
            Some(moved_to.clone()),
            "the recorded cwd follows the pane rather than staying stale"
        );

        shutdown_test_runtimes(&mut app);
        let _ = std::fs::remove_dir_all(moved_to.parent().unwrap_or(&moved_to));
    }

    #[tokio::test]
    async fn respawn_does_not_pull_focus_to_the_pane_s_workspace() {
        let (mut app, pane_id, _) = app_with_single_pane_workspace();
        app.state
            .workspaces
            .push(crate::workspace::Workspace::test_new("elsewhere"));
        app.state.active = Some(1);
        app.state.selected = 1;

        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::LaunchArgv));

        assert_eq!(
            app.state.active,
            Some(1),
            "a scripted respawn of a background pane must not move the UI"
        );

        shutdown_test_runtimes(&mut app);
    }

    #[tokio::test]
    async fn replaced_runtime_exit_does_not_close_the_respawned_pane() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();

        // The first respawn installs a runtime; the second replaces a live one,
        // which is the case that produces a stale exit for this pane.
        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::LaunchArgv));
        assert!(app
            .terminal_runtimes
            .get(&terminal_id)
            .and_then(|runtime| runtime.child_pid())
            .is_some());
        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::LaunchArgv));
        assert!(
            app.respawn_replaced_runtimes.contains(&pane_id),
            "the replaced runtime's exit is expected and must be absorbed"
        );

        app.handle_internal_event(AppEvent::PaneDied {
            pane_id,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });

        assert!(
            app.find_pane(pane_id).is_some(),
            "the pane is already running its replacement, so it must not close"
        );
        assert!(
            !app.respawn_replaced_runtimes.contains(&pane_id),
            "one entry absorbs exactly one exit"
        );

        shutdown_test_runtimes(&mut app);
    }

    // Fork issue 301: a mark whose runtime never reported its exit (a core
    // stream forgotten before its CLOSE) does not swallow the exit of the
    // runtime the pane runs now.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stale_replaced_mark_does_not_swallow_the_current_runtimes_exit() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        app.state.default_shell = "/bin/cat".into();
        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::Shell));
        app.respawn_replaced_runtimes.insert(pane_id);
        let runtime = app.terminal_runtimes.get(&terminal_id).unwrap();
        let pid = runtime.child_pid().expect("a running shell");
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.find_pane(pane_id).is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the current runtime's exit was swallowed"
            );
            app.drain_internal_events();
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(!app.respawn_replaced_runtimes.contains(&pane_id));
        shutdown_test_runtimes(&mut app);
    }

    // Fork issue 301: a pane with no runtime that waits to start again
    // (suspended) runs nothing an exit could be about, so an exit keeps it;
    // a pane that waits for nothing still closes.
    #[test]
    fn an_exit_while_the_pane_waits_to_resume_keeps_it() {
        let (mut app, pane_id, _) = app_with_single_pane_workspace();
        assert!(app.state.suspend_pane(
            pane_id,
            std::time::Instant::now(),
            crate::terminal::state::Suspension::new(crate::platform::SuspendCause::TerminalGone),
        ));
        app.handle_internal_event(AppEvent::PaneDied {
            pane_id,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });
        assert!(app.find_pane(pane_id).is_some(), "the suspended pane stays");

        let (mut app, pane_id, _) = app_with_single_pane_workspace();
        app.handle_internal_event(AppEvent::PaneDied {
            pane_id,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });
        assert!(app.find_pane(pane_id).is_none(), "other exits still close");
    }

    #[tokio::test]
    async fn respawn_pane_runtime_shell_target_ignores_the_launch_argv() {
        let (mut app, pane_id, terminal_id) = app_with_single_pane_workspace();
        let terminal = app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist");
        terminal.launch_argv = Some(vec!["definitely-not-a-real-command".to_string()]);

        assert!(app.respawn_pane_runtime(pane_id, RespawnTarget::Shell));

        assert!(
            app.state
                .terminals
                .get(&terminal_id)
                .is_some_and(|terminal| terminal.launch_argv.is_none()),
            "the agent-exit path leaves a shell behind, so the argv is dropped"
        );

        shutdown_test_runtimes(&mut app);
    }

    #[cfg(windows)]
    #[test]
    fn windows_powershell_exit_after_agent_process_exit_respawns_shell() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let workspace = crate::workspace::Workspace::test_new("powershell");
        let pane_id = workspace.tabs[0].root_pane;
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        app.state.default_shell = "powershell.exe".into();
        app.state.shell_mode = crate::config::ShellModeConfig::NonLogin;

        app.handle_internal_event(AppEvent::StateChanged {
            pane_id,
            agent: Some(crate::detect::Agent::OpenCode),
            state: AgentState::Idle,
            visible_blocker: false,
            visible_working: false,
            background_work: false,
            blocked_reason: None,
            process_exited: true,
            observed_at: std::time::Instant::now(),
        });

        assert_eq!(
            app.runtime_exit_action(pane_id),
            RuntimeExitAction::RespawnShell
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_powershell_exit_without_recent_agent_process_exit_closes_pane() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let workspace = crate::workspace::Workspace::test_new("powershell");
        let pane_id = workspace.tabs[0].root_pane;
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        app.state.default_shell = "powershell.exe".into();
        app.state.shell_mode = crate::config::ShellModeConfig::NonLogin;

        assert_eq!(
            app.runtime_exit_action(pane_id),
            RuntimeExitAction::ClosePane
        );
    }

    #[test]
    fn stalled_worktree_runtime_exit_closes_pane() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let workspace = crate::workspace::Workspace::test_new("worktree");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        #[cfg(windows)]
        {
            app.state.default_shell = "powershell.exe".into();
            app.state.shell_mode = crate::config::ShellModeConfig::NonLogin;
            let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
            terminal.set_detected_state(Some(Agent::Codex), AgentState::Working);
            terminal.set_detected_state_with_screen_signals_at(
                Some(Agent::Codex),
                AgentState::Idle,
                false,
                false,
                false,
                true,
                std::time::Instant::now(),
            );
            assert_eq!(
                app.runtime_exit_action(pane_id),
                RuntimeExitAction::RespawnShell
            );
        }
        app.pending_worktree_remove_runtime_exits.insert(pane_id, 1);
        app.pending_worktree_remove_runtime_restores
            .insert(pane_id, 8);

        app.handle_internal_event(AppEvent::WorktreeRuntimeRestoreFailed {
            pane_id,
            operation_id: 7,
        });
        assert_eq!(
            app.pending_worktree_remove_runtime_restores.get(&pane_id),
            Some(&8)
        );
        assert!(app.event_rx.try_recv().is_err());

        app.handle_internal_event(AppEvent::WorktreeRuntimeRestoreFailed {
            pane_id,
            operation_id: 8,
        });

        assert!(app.find_pane(pane_id).is_none());
        assert!(app.terminal_runtimes.get(&terminal_id).is_none());
        assert!(app.pending_worktree_remove_runtime_exits.is_empty());
        assert!(app.pending_worktree_remove_runtime_restores.is_empty());
    }

    #[test]
    fn terminal_delivery_does_not_refresh_existing_targeted_toast() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let mut workspace = crate::workspace::Workspace::test_new("stale");
        workspace.custom_name = None;
        workspace.identity_cwd = "/__herdr_original__".into();
        let root = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(root).cloned().unwrap();
        let workspace_id = workspace.id.clone();
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        app.state.terminals.get_mut(&terminal_id).unwrap().cwd = "/__herdr_projects__".into();
        app.state.active = None;
        app.state.selected = 0;
        app.state.mode = Mode::Terminal;
        app.state.toast_config.delivery = crate::config::ToastDelivery::Terminal;

        app.handle_internal_event(AppEvent::StateChanged {
            pane_id: root,
            agent: Some(Agent::Codex),
            state: AgentState::Working,
            visible_blocker: false,
            visible_working: false,
            background_work: false,
            blocked_reason: None,
            process_exited: false,
            observed_at: std::time::Instant::now(),
        });
        app.state.toast = Some(crate::app::state::ToastNotification {
            kind: ToastKind::Finished,
            title: "codex finished".into(),
            context: "__herdr_original__ · 1".into(),
            position: None,
            target: Some(crate::app::state::ToastTarget {
                workspace_id,
                pane_id: root,
            }),
            anchor_pane: None,
        });

        app.handle_internal_event(AppEvent::StateChanged {
            pane_id: root,
            agent: Some(Agent::Codex),
            state: AgentState::Idle,
            visible_blocker: false,
            visible_working: false,
            background_work: false,
            blocked_reason: None,
            process_exited: false,
            observed_at: std::time::Instant::now(),
        });

        assert_eq!(
            app.state.toast.as_ref().map(|toast| toast.context.as_str()),
            Some("__herdr_original__ · 1")
        );
    }
}
