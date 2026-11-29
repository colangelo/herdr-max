use std::time::{Duration, Instant};

use super::{
    background_update_check_enabled, App, AUTO_UPDATE_CHECK_INTERVAL, MIN_RENDER_INTERVAL,
};

/// How often a server checks it still reaches macOS services (fork issue 228).
const MACOS_SERVICES_CHECK_INTERVAL: Duration = Duration::from_secs(60);
fn retain_detached_process_after_wait(
    pid: u32,
    result: std::io::Result<Option<std::process::ExitStatus>>,
) -> bool {
    match result {
        Ok(None) => true,
        Ok(Some(_)) => false,
        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => true,
        Err(err) => {
            tracing::warn!(pid, err = %err, "failed to reap detached process");
            false
        }
    }
}

impl App {
    pub(crate) fn reap_finished_detached_processes(&mut self) {
        self.detached_process_children
            .retain_mut(|child| retain_detached_process_after_wait(child.id(), child.try_wait()));
    }

    pub(crate) fn shutdown_terminal_runtime(&mut self, terminal_id: crate::terminal::TerminalId) {
        self.cancel_idle_moves_of(&terminal_id);
        if let Some(runtime) = self.terminal_runtimes.remove(&terminal_id) {
            let unended = runtime.shutdown();
            self.report_unended_core_program(unended);
        }
    }

    pub(crate) fn shutdown_detached_terminal_runtimes(&mut self) {
        let terminal_ids = std::mem::take(&mut self.state.terminal_runtime_shutdowns);
        for terminal_id in terminal_ids {
            self.shutdown_terminal_runtime(terminal_id);
        }
        self.forget_closed_panes_second_exit();
    }

    /// Drops the second-exit marks of panes no workspace holds any more
    /// (fork issue 351): every close of a pane, a tab or a workspace ends
    /// here, and a closed pane's exits close nothing.
    fn forget_closed_panes_second_exit(&mut self) {
        if self.moved_second_exit.is_empty() {
            return;
        }
        let mut marks = std::mem::take(&mut self.moved_second_exit);
        marks.retain(|pane_id| self.find_pane(*pane_id).is_some());
        self.moved_second_exit = marks;
    }

    pub(crate) fn sync_agent_metadata_deadline(&mut self) {
        self.agent_metadata_deadline = self.state.next_agent_metadata_expiry();
    }

    pub(crate) fn expire_due_metadata(&mut self, now: Instant) -> bool {
        let Some(deadline) = self
            .agent_metadata_deadline
            .filter(|deadline| now >= *deadline)
        else {
            return false;
        };
        self.expire_metadata_at(deadline, now);
        true
    }

    pub(crate) fn expire_metadata_at(&mut self, deadline: Instant, now: Instant) {
        let previous_toast = self.state.toast.clone();
        for update in self.state.expire_agent_metadata_at(deadline, now) {
            self.refresh_new_herdr_toast_context_for_update(&update, &previous_toast);
            self.emit_pane_state_update(&update);
        }
        let (panes, workspaces) = self.state.expire_metadata_tokens(now);
        for (ws_idx, pane_id) in panes {
            self.emit_pane_updated(ws_idx, pane_id);
        }
        for ws_idx in workspaces {
            self.emit_workspace_token_updated(ws_idx);
        }
        self.sync_agent_metadata_deadline();
    }

    pub(crate) fn can_render_now(&self, now: Instant) -> bool {
        match self.last_render_at {
            Some(last_render_at) => now.duration_since(last_render_at) >= MIN_RENDER_INTERVAL,
            None => true,
        }
    }

    pub(crate) fn can_present_now(&self, now: Instant) -> bool {
        match self.last_presentation_at {
            Some(last_presentation_at) => {
                now.duration_since(last_presentation_at) >= MIN_RENDER_INTERVAL
            }
            None => true,
        }
    }

    pub(crate) fn record_render_attempt(&mut self, now: Instant, presentation: bool) {
        self.last_render_at = Some(now);
        if presentation {
            self.last_presentation_at = Some(now);
        }
    }

    pub(crate) fn run_auto_update_check(&mut self) {
        if !background_update_check_enabled(
            self.policy.background_updates,
            self.update_version_check_enabled,
        ) {
            self.next_auto_update_check = None;
            return;
        }

        self.next_auto_update_check = self
            .state
            .update_available
            .is_none()
            .then_some(Instant::now() + AUTO_UPDATE_CHECK_INTERVAL);

        if self.state.update_available.is_some() {
            return;
        }

        let update_tx = self.event_tx.clone();
        if let Err(err) = crate::thread_spawn::spawn_named("herdr-update-check", move || {
            crate::update::auto_update(update_tx)
        }) {
            tracing::warn!(err = %err, "failed to spawn update check thread");
        }
    }

    /// Checks that the server still reaches macOS services through its Mach
    /// bootstrap. A logout can take the bootstrap of a server that runs in the
    /// login session's context with it, and every pane it starts after that
    /// fails DNS, keychain and launchctl calls
    /// (https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/228).
    /// Returns whether the result changed.
    pub(crate) fn run_macos_services_check(&mut self, now: Instant) -> bool {
        let services = crate::platform::macos_services();
        // One bootstrap lookup a minute; nothing to watch off macOS.
        self.next_macos_services_check = services.map(|_| now + MACOS_SERVICES_CHECK_INTERVAL);
        if services == self.macos_services {
            return false;
        }
        match services {
            Some(services) if !services.reachable => tracing::warn!(
                context = services.context.as_str(),
                "server can no longer reach macOS services; run `herdr server restart` from a working terminal"
            ),
            Some(services) => tracing::info!(
                context = services.context.as_str(),
                "server reaches macOS services"
            ),
            None => {}
        }
        self.macos_services = services;
        true
    }

    /// Whether the server has lost its macOS services, for clients to warn about.
    pub(crate) fn macos_services_lost(&self) -> bool {
        self.macos_services
            .is_some_and(|services| !services.reachable)
    }

    pub(crate) fn run_agent_manifest_update_check(&mut self) {
        if !background_update_check_enabled(
            self.policy.background_updates,
            self.update_manifest_check_enabled,
        ) {
            self.next_agent_manifest_update_check = None;
            return;
        }

        self.next_agent_manifest_update_check = Some(Instant::now() + AUTO_UPDATE_CHECK_INTERVAL);

        let manifest_update_tx = self.event_tx.clone();
        if let Err(err) = crate::thread_spawn::spawn_named("herdr-manifest-check", move || {
            crate::detect::manifest_update::auto_update(manifest_update_tx)
        }) {
            tracing::warn!(err = %err, "failed to spawn agent manifest check thread");
        }
    }

    pub(crate) fn next_headless_loop_deadline_with_git_refresh(
        &self,
        now: Instant,
        needs_render: bool,
        include_git_refresh: bool,
    ) -> Option<Instant> {
        let render_deadline = if needs_render {
            self.last_render_at
                .map(|last_render_at| last_render_at + MIN_RENDER_INTERVAL)
                .filter(|deadline| *deadline > now)
        } else {
            None
        };

        [
            self.config_diagnostic_deadline,
            self.toast_deadline,
            self.state.next_pending_agent_notification_deadline(),
            self.state.next_managed_agent_deadline(),
            self.state.sync_deadline(),
            self.state.agent_hint_deadline(),
            include_git_refresh
                .then(|| self.git_refresh_deadline())
                .flatten(),
            self.restored_worktree_validation_retry_at,
            self.next_auto_update_check,
            self.next_agent_manifest_update_check,
            self.next_macos_services_check,
            self.suspended_pane_resume_deadline(),
            self.core_waiting_deadline(),
            self.machine_poll_deadline(),
            self.default_workspace_reopen.deadline(),
            self.agent_metadata_deadline,
            self.pending_agent_resume_deadline,
            self.pending_host_appearance_deadline,
            self.session_save_deadline,
            self.core_spaces_deadline,
            self.next_tab_bar_status_deadline(),
            render_deadline,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    #[cfg(test)]
    pub(crate) fn drain_internal_events(&mut self) -> bool {
        self.drain_internal_events_up_to(super::APP_EVENT_DRAIN_LIMIT)
            .1
    }

    #[cfg(test)]
    pub(crate) fn drain_all_internal_events(&mut self) -> bool {
        let mut changed = false;
        loop {
            let (had_event, batch_changed) =
                self.drain_internal_events_up_to(super::APP_EVENT_DRAIN_LIMIT);
            changed |= batch_changed;
            if !had_event {
                break;
            }
        }
        changed
    }

    #[cfg(test)]
    fn drain_internal_events_up_to(&mut self, limit: usize) -> (bool, bool) {
        let mut had_event = false;
        let mut changed = false;
        for _ in 0..limit {
            let Ok(ev) = self.event_rx.try_recv() else {
                break;
            };
            had_event = true;
            changed |= self.handle_internal_event_with_render_impact(ev);
        }
        (had_event, changed)
    }
}

// Restored fork items (v0.9.3 sync): re-home next to their kin later.
impl App {
    /// Clears temporary copied-token highlights, such as after double-click copy.
    /// Drop the hints whose time is up, through the same path a report takes so
    /// the pane's state change reaches notifications and events. `true` when
    /// something was due.
    pub(crate) fn expire_agent_hints(&mut self, now: Instant) -> bool {
        let due = self.state.due_agent_hint_panes(now);
        for pane_id in &due {
            self.handle_internal_event(crate::events::AppEvent::AgentHintExpired {
                pane_id: *pane_id,
                now,
            });
        }
        !due.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

    #[test]
    fn hidden_render_attempt_keeps_presentation_cadence_available() {
        let (mut app, _) = test_app_with_pane();
        let initial_presentation = Instant::now();
        app.record_render_attempt(initial_presentation, true);

        let hidden_attempt = initial_presentation + MIN_RENDER_INTERVAL;
        app.record_render_attempt(hidden_attempt, false);
        let foreground_echo = hidden_attempt + Duration::from_millis(1);

        assert!(!app.can_render_now(foreground_echo));
        assert!(app.can_present_now(foreground_echo));
    }

    #[test]
    fn interrupted_detached_process_wait_keeps_child_for_retry() {
        let interrupted = std::io::Error::new(std::io::ErrorKind::Interrupted, "test interrupt");

        assert!(retain_detached_process_after_wait(42, Err(interrupted)));
    }

    // Fork issue 351: closing a tab or a workspace drops the second-exit
    // marks of the panes it closed, and keeps those of the panes that stay.
    #[test]
    fn closing_a_tab_or_a_workspace_drops_its_panes_second_exit_marks() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let mut first = Workspace::test_new("first");
        first.test_add_tab(None);
        app.state.workspaces = vec![first, Workspace::test_new("second")];
        app.state.active = Some(0);
        app.state.confirm_close = false;
        app.state.ensure_test_terminals();
        let kept = app.state.workspaces[0].tabs[0].root_pane;
        let in_tab = app.state.workspaces[0].tabs[1].root_pane;
        let in_workspace = app.state.workspaces[1].tabs[0].root_pane;
        app.moved_second_exit.extend([kept, in_tab, in_workspace]);
        let close = |app: &mut App, method: &str, params: serde_json::Value| {
            let response = app.handle_api_request(
                serde_json::from_value(
                    serde_json::json!({"id": "req", "method": method, "params": params}),
                )
                .expect("request"),
            );
            assert!(response.contains("\"result\""), "{method}: {response}");
        };
        let tab_id = app.public_tab_id(0, 1).expect("tab");
        close(&mut app, "tab.close", serde_json::json!({"tab_id": tab_id}));
        assert!(
            !app.moved_second_exit.contains(&in_tab),
            "the tab's mark stays"
        );
        let workspace_id = app.public_workspace_id(1);
        close(
            &mut app,
            "workspace.close",
            serde_json::json!({"workspace_id": workspace_id}),
        );
        assert!(
            !app.moved_second_exit.contains(&in_workspace),
            "the workspace's mark stays"
        );
        assert!(
            app.moved_second_exit.contains(&kept),
            "an open pane lost its mark"
        );
        app.state.assert_invariants_for_test();
    }

    fn test_app_with_pane() -> (super::super::App, crate::layout::PaneId) {
        let mut app = super::super::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            tokio::sync::mpsc::unbounded_channel().1,
            crate::api::EventHub::default(),
        );
        let ws = Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        app.state.workspaces.push(ws);
        app.state.active = Some(0);
        app.state.view.pane_infos.push(crate::layout::PaneInfo {
            id: pane_id,
            rect: ratatui::layout::Rect::new(0, 0, 80, 24),
            inner_rect: ratatui::layout::Rect::new(0, 0, 80, 24),
            scrollbar_rect: None,
            borders: ratatui::widgets::Borders::NONE,
            is_focused: true,
        });
        (app, pane_id)
    }
}
