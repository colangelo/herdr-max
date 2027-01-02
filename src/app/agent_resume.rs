use std::time::Instant;

use bytes::Bytes;
use ratatui::layout::Rect;

use super::App;

struct PendingAgentResumeCandidate {
    pane_id: crate::layout::PaneId,
    terminal_id: crate::terminal::TerminalId,
    cwd: std::path::PathBuf,
    plan: crate::agent_resume::AgentResumePlan,
    rows: u16,
    cols: u16,
}

impl App {
    pub(crate) fn has_pending_agent_resumes(&self) -> bool {
        self.state
            .terminals
            .values()
            .any(|terminal| terminal.pending_agent_resume_plan.is_some())
    }

    pub(crate) fn sync_pending_agent_resume_deadline(&mut self, now: Instant) {
        self.sync_pending_agent_resume_deadline_inner(now);
        self.fold_resume_retry_deadline();
    }

    fn sync_pending_agent_resume_deadline_inner(&mut self, now: Instant) {
        if !self.has_pending_agent_resumes() {
            self.pending_agent_resume_deadline = None;
            self.next_agent_resume_at = None;
            return;
        }
        if self.pending_agent_resume_candidates().is_empty() {
            self.pending_agent_resume_deadline = None;
            return;
        }
        if let Some(next) = self.next_agent_resume_at {
            self.pending_agent_resume_deadline = Some(next);
        } else {
            self.pending_agent_resume_deadline
                .get_or_insert(now + super::PENDING_AGENT_RESUME_THEME_WAIT);
        }
    }

    pub(crate) fn pending_agent_resume_due(&self, now: Instant) -> bool {
        self.pending_agent_resume_deadline
            .is_some_and(|deadline| now >= deadline)
    }

    pub(crate) fn start_pending_agent_resumes(
        &mut self,
        now: Instant,
        allow_empty_theme: bool,
    ) -> bool {
        // A restored agent that died at boot is looked at here too (issue 177).
        let retried = self.run_resume_retries(now);
        // Geometry/theme events can also enter here; they must not bypass spacing.
        if self.next_agent_resume_at.is_some_and(|next| now < next) {
            self.fold_resume_retry_deadline();
            return retried;
        }
        let pending = self.pending_agent_resume_candidates();
        let mut changed = false;
        for candidate in pending {
            if self.terminal_runtimes.get(&candidate.terminal_id).is_some() {
                continue;
            }
            changed |= self.start_pending_agent_resume(candidate, allow_empty_theme, false);
            if changed && !self.startup_per_agent_delay.is_zero() {
                self.next_agent_resume_at = Some(now + self.startup_per_agent_delay);
                self.pending_agent_resume_deadline = self.next_agent_resume_at;
                break;
            }
        }

        if changed {
            self.schedule_session_save();
        }
        if !self.has_pending_agent_resumes() || self.pending_agent_resume_candidates().is_empty() {
            self.pending_agent_resume_deadline = None;
        }
        if !self.has_pending_agent_resumes() {
            self.next_agent_resume_at = None;
        }
        self.fold_resume_retry_deadline();
        changed || retried
    }

    fn pending_agent_resume_candidates(&self) -> Vec<PendingAgentResumeCandidate> {
        let terminal_area = self.state.view.terminal_area;
        if terminal_area.width == 0 || terminal_area.height == 0 {
            return Vec::new();
        };

        let mut pending = Vec::new();
        for (ws_idx, ws) in self.state.workspaces.iter().enumerate() {
            for (tab_idx, tab) in ws.tabs.iter().enumerate() {
                for info in
                    self.pending_agent_resume_pane_infos(ws_idx, tab_idx, tab, terminal_area)
                {
                    let Some(pane) = tab.panes.get(&info.id) else {
                        continue;
                    };
                    if self
                        .terminal_runtimes
                        .get(&pane.attached_terminal_id)
                        .is_some()
                        || self.pane_closes.agent_waits(&pane.attached_terminal_id)
                    {
                        continue;
                    }
                    let Some(terminal) = self.state.terminals.get(&pane.attached_terminal_id)
                    else {
                        continue;
                    };
                    let Some(plan) = terminal.pending_agent_resume_plan.clone() else {
                        continue;
                    };
                    pending.push(PendingAgentResumeCandidate {
                        pane_id: info.id,
                        terminal_id: pane.attached_terminal_id.clone(),
                        cwd: terminal.cwd.clone(),
                        plan,
                        rows: info.inner_rect.height,
                        cols: info.inner_rect.width,
                    });
                }
            }
        }
        pending
    }

    fn pending_agent_resume_pane_infos(
        &self,
        ws_idx: usize,
        tab_idx: usize,
        tab: &crate::workspace::Tab,
        terminal_area: Rect,
    ) -> Vec<crate::layout::PaneInfo> {
        let mut pane_infos = derived_pending_agent_resume_pane_infos(
            tab,
            terminal_area,
            self.state.pane_borders,
            self.state.pane_gaps,
            self.state.pane_outer_borders,
        );

        if self.state.active == Some(ws_idx)
            && self
                .state
                .workspaces
                .get(ws_idx)
                .is_some_and(|ws| tab_idx == ws.active_tab_index())
        {
            for visible_info in &self.state.view.pane_infos {
                if let Some(info) = pane_infos
                    .iter_mut()
                    .find(|info| info.id == visible_info.id)
                {
                    *info = visible_info.clone();
                } else {
                    pane_infos.push(visible_info.clone());
                }
            }
        }

        pane_infos
    }

    pub(crate) fn start_pending_agent_resume_for_terminal(
        &mut self,
        terminal_id: &crate::terminal::TerminalId,
        rows: u16,
        cols: u16,
        allow_empty_theme: bool,
    ) -> bool {
        self.start_agent_of_terminal(terminal_id, (rows, cols), allow_empty_theme, false)
    }

    /// `soon`: the main loop waits only a moment for herdr-core
    /// (`RuntimeChoice::PreferredSoon`).
    pub(super) fn start_agent_of_terminal(
        &mut self,
        terminal_id: &crate::terminal::TerminalId,
        (rows, cols): (u16, u16),
        allow_empty_theme: bool,
        soon: bool,
    ) -> bool {
        if self.terminal_runtimes.get(terminal_id).is_some()
            || self.pane_closes.agent_waits(terminal_id)
        {
            return false;
        }
        let Some((pane_id, cwd, plan)) = self.state.workspaces.iter().find_map(|ws| {
            ws.tabs.iter().find_map(|tab| {
                tab.layout.pane_ids().into_iter().find_map(|pane_id| {
                    let pane = tab.panes.get(&pane_id)?;
                    if &pane.attached_terminal_id != terminal_id {
                        return None;
                    }
                    let terminal = self.state.terminals.get(terminal_id)?;
                    Some((
                        pane_id,
                        terminal.cwd.clone(),
                        terminal.pending_agent_resume_plan.clone()?,
                    ))
                })
            })
        }) else {
            return false;
        };

        let candidate = PendingAgentResumeCandidate {
            pane_id,
            terminal_id: terminal_id.clone(),
            cwd,
            plan,
            rows,
            cols,
        };
        let changed = self.start_pending_agent_resume(candidate, allow_empty_theme, soon);
        if changed {
            self.schedule_session_save();
        }
        if !self.has_pending_agent_resumes() {
            self.pending_agent_resume_deadline = None;
        }
        changed
    }

    fn start_pending_agent_resume(
        &mut self,
        candidate: PendingAgentResumeCandidate,
        allow_empty_theme: bool,
        soon: bool,
    ) -> bool {
        let PendingAgentResumeCandidate {
            pane_id,
            terminal_id,
            cwd,
            plan,
            rows,
            cols,
        } = candidate;
        let (spawn, finish) = match self.agent_resume_launch(
            pane_id,
            &terminal_id,
            cwd,
            &plan,
            rows,
            cols,
            allow_empty_theme,
        ) {
            AgentResumeLaunch::NotNow => return false,
            AgentResumeLaunch::Settled => return true,
            AgentResumeLaunch::Spawn(spawn, finish) => (spawn, finish),
        };
        let spawn = if soon { spawn.soon() } else { *spawn };
        match spawn.run() {
            Ok(runtime) => self.finish_agent_resume(pane_id, terminal_id, finish, runtime),
            Err(err) => {
                tracing::warn!(
                    pane = pane_id.raw(),
                    terminal = %terminal_id,
                    agent = %plan.agent,
                    err = %err,
                    "failed to start shell for deferred agent resume"
                );
                if let Some(terminal) = self.state.terminals.get_mut(&terminal_id) {
                    terminal.pending_agent_resume_plan = None;
                    terminal.restore_error = Some(format!("Could not start the saved shell: {err}. Fix the shell configuration and restart this session."));
                    terminal.revision = terminal.revision.saturating_add(1);
                }
                true
            }
        }
    }

    /// The shell that types `plan`'s resume command, without starting it.
    /// `Settled` when the pane cannot resume and now says why.
    // The launch threads the pane's geometry and plan, as the start does.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn agent_resume_launch(
        &mut self,
        pane_id: crate::layout::PaneId,
        terminal_id: &crate::terminal::TerminalId,
        cwd: std::path::PathBuf,
        plan: &crate::agent_resume::AgentResumePlan,
        rows: u16,
        cols: u16,
        allow_empty_theme: bool,
    ) -> AgentResumeLaunch {
        if self.state.host_terminal_theme.is_empty() && !allow_empty_theme {
            return AgentResumeLaunch::NotNow;
        }

        let session_name = self
            .state
            .terminals
            .get(terminal_id)
            .and_then(|terminal| terminal.agent_name.clone());
        let argv = typed_resume_argv(plan, &self.codex_app_server, &cwd, session_name.as_deref());
        let codex_thread = (plan.agent == "codex")
            .then(|| codex_resume_thread_id(&plan.argv))
            .flatten();
        let Some(resume_command) = shell_command_from_argv(&argv) else {
            tracing::warn!(
                pane = pane_id.raw(),
                terminal = %terminal_id,
                agent = %plan.agent,
                "failed to start deferred agent resume with empty argv"
            );
            return AgentResumeLaunch::NotNow;
        };
        let Some(launch_env) = self
            .find_pane(pane_id)
            .and_then(|(ws_idx, _)| self.pane_launch_env(ws_idx, pane_id, Vec::new()))
        else {
            return AgentResumeLaunch::NotNow;
        };

        if !cwd.is_dir() {
            if let Some(terminal) = self.state.terminals.get_mut(terminal_id) {
                terminal.pending_agent_resume_plan = None;
                terminal.restore_error = Some("Saved directory is unavailable. Restore the directory and restart this session.".into());
                terminal.revision = terminal.revision.saturating_add(1);
            }
            return AgentResumeLaunch::Settled;
        }

        let program = self.shell_program();
        let spawn = self.runtime_spawn(pane_id, rows, cols, cwd, launch_env, program);
        AgentResumeLaunch::Spawn(
            Box::new(spawn),
            AgentResumeFinish {
                command: resume_command,
                agent: plan.agent.clone(),
                codex_thread,
            },
        )
    }

    /// Types the resume command into the shell `runtime` runs and installs
    /// it for `terminal_id`. False when the command could not be sent.
    pub(super) fn finish_agent_resume(
        &mut self,
        pane_id: crate::layout::PaneId,
        terminal_id: crate::terminal::TerminalId,
        finish: AgentResumeFinish,
        runtime: crate::terminal::TerminalRuntime,
    ) -> bool {
        let AgentResumeFinish {
            command,
            agent,
            codex_thread,
        } = finish;
        let retry_command = command.clone();
        let mut input = command;
        input.push('\r');
        // Restore relaunches the agent; that is not activity in the pane.
        if let Err(err) = runtime.try_send_bytes_untracked(Bytes::from(input)) {
            tracing::warn!(
                pane = pane_id.raw(),
                terminal = %terminal_id,
                agent = %agent,
                err = %err,
                "failed to send deferred agent resume command to shell"
            );
            runtime.shutdown();
            return false;
        }

        let new_location = super::api::core_location(&runtime);
        let replaced = self.terminal_runtimes.insert(terminal_id.clone(), runtime);
        self.tell_if_core_location_changed(pane_id, replaced.as_ref(), new_location);
        self.watch_resume(
            terminal_id.clone(),
            super::agent_resume_retry::ResumeRetry::new(
                pane_id,
                retry_command,
                agent,
                Instant::now(),
            )
            .resuming(
                self.state
                    .terminals
                    .get(&terminal_id)
                    .map(|terminal| terminal.resume_identity())
                    .unwrap_or_default(),
            ),
        );
        let mut agent_name = None;
        if let Some(terminal) = self.state.terminals.get_mut(&terminal_id) {
            terminal.pending_agent_resume_plan = None;
            terminal.respawn_shell_on_exit = false;
            agent_name = terminal.agent_name.clone();
        }
        if let (Some(socket), Some(thread_id), Some(name)) = (
            self.codex_app_server.naming_socket(),
            codex_thread,
            agent_name,
        ) {
            crate::codex_app_server::spawn_name_job(
                socket.to_path_buf(),
                crate::codex_app_server::NameJob::Known {
                    thread_id,
                    name,
                    only_if_unnamed: false,
                },
                None,
            );
        }
        true
    }
}

/// What starting an agent's resume found (core-phase3 D2 splits the start
/// so the spawn can run off the server loop).
pub(super) enum AgentResumeLaunch {
    /// Not now; the pending-resume loop tries again.
    NotNow,
    /// The pane cannot resume and says why.
    Settled,
    Spawn(Box<super::pane_resume::RuntimeSpawn>, AgentResumeFinish),
}

/// What to type into the shell once it runs.
pub(super) struct AgentResumeFinish {
    command: String,
    agent: String,
    codex_thread: Option<String>,
}

fn derived_pending_agent_resume_pane_infos(
    tab: &crate::workspace::Tab,
    terminal_area: Rect,
    pane_borders: crate::config::PaneBordersConfig,
    pane_gaps: bool,
    pane_outer_borders: bool,
) -> Vec<crate::layout::PaneInfo> {
    crate::ui::apply_pane_chrome(
        tab.layout.panes(terminal_area),
        pane_borders,
        pane_gaps,
        pane_outer_borders,
    )
    .into_iter()
    .map(|mut info| {
        let pane_inner = crate::ui::pane_inner_rect(info.rect, info.borders);
        info.inner_rect = stable_terminal_inner_rect(pane_inner);
        info
    })
    .collect()
}

fn stable_terminal_inner_rect(pane_inner: Rect) -> Rect {
    if pane_inner.width <= 4 {
        return pane_inner;
    }

    Rect::new(
        pane_inner.x,
        pane_inner.y,
        pane_inner.width.saturating_sub(1),
        pane_inner.height,
    )
}

fn shell_command_from_argv(argv: &[String]) -> Option<String> {
    let mut parts = argv.iter();
    let first = shell_quote(parts.next()?);
    let mut command = first;
    for part in parts {
        command.push(' ');
        command.push_str(&shell_quote(part));
    }
    Some(command)
}

fn shell_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    if value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'_' | b'-' | b'.' | b'/' | b':' | b'@' | b'%' | b'+' | b'='
            )
    }) {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The command a restore types for `plan`. The typing path and the
/// `agent_session.restore_argv` dry run both build it here, so the dry run is
/// what restore types (fork issue 201).
pub(super) fn typed_resume_argv(
    plan: &crate::agent_resume::AgentResumePlan,
    codex_app_server: &crate::codex_app_server::CodexAppServer,
    cwd: &std::path::Path,
    session_name: Option<&str>,
) -> Vec<String> {
    with_session_name(
        resume_argv(plan, codex_app_server, cwd),
        &plan.agent,
        session_name,
    )
}

/// The argv a deferred resume runs: the plan's, plus for Codex the
/// shared-daemon arguments when enabled.
///
/// The daemon's socket does not survive a reboot (fork issue 134): a restore
/// that typed `--remote unix://<socket>` for a socket that is not there made
/// Codex fail with "failed to connect to remote app server". With the socket
/// missing, the daemon arguments are left off, and a `--remote unix://` the
/// plan itself carried to a missing socket is dropped, so Codex resumes
/// locally.
fn resume_argv(
    plan: &crate::agent_resume::AgentResumePlan,
    codex_app_server: &crate::codex_app_server::CodexAppServer,
    cwd: &std::path::Path,
) -> Vec<String> {
    resume_argv_with(plan, codex_app_server, cwd, std::path::Path::exists)
}

fn resume_argv_with(
    plan: &crate::agent_resume::AgentResumePlan,
    codex_app_server: &crate::codex_app_server::CodexAppServer,
    cwd: &std::path::Path,
    socket_exists: impl Fn(&std::path::Path) -> bool,
) -> Vec<String> {
    let mut argv = plan.argv.clone();
    if plan.agent != "codex" {
        return argv;
    }
    argv = without_missing_remote(&argv, &socket_exists);
    // The daemon refuses a resume that sets the sandbox or the approval
    // policy, and dropping those would widen the pane's permissions to the
    // daemon's default. Resume such a pane locally, with its own flags.
    if crate::codex_app_server::has_permission_override(argv.get(1..).unwrap_or_default()) {
        return without_remote_where(&argv, |_| true);
    }
    let daemon_up = codex_app_server.socket().is_some_and(&socket_exists);
    if daemon_up {
        let extra = codex_app_server.launch_args(cwd, argv.get(1..).unwrap_or_default());
        argv.extend(extra);
    } else if codex_app_server.socket().is_some() {
        tracing::warn!("codex app-server socket is not there; resuming locally");
    }
    argv
}

/// `argv` without a `--remote unix://<path>` whose socket is gone, in either
/// spelling. Another kind of remote (`ws://`) is left alone.
fn without_missing_remote(
    argv: &[String],
    socket_exists: &impl Fn(&std::path::Path) -> bool,
) -> Vec<String> {
    without_remote_where(argv, |value| {
        value
            .strip_prefix("unix://")
            .is_some_and(|path| !socket_exists(std::path::Path::new(path)))
    })
}

/// `argv` without each `--remote <value>`, in either spelling, whose value
/// `drop` accepts.
fn without_remote_where(argv: &[String], drop: impl Fn(&str) -> bool) -> Vec<String> {
    let mut kept = Vec::with_capacity(argv.len());
    let mut index = 0;
    while index < argv.len() {
        let word = &argv[index];
        if let Some(value) = word.strip_prefix("--remote=") {
            if drop(value) {
                index += 1;
                continue;
            }
        } else if word == "--remote" {
            if let Some(value) = argv.get(index + 1) {
                if drop(value) {
                    index += 2;
                    continue;
                }
            }
        }
        kept.push(word.clone());
        index += 1;
    }
    kept
}

/// A Claude resume command with the pane's agent name as the session's display
/// name (`--name`), so Claude Code shows it again after a restore (fork issue
/// 136). Left alone when the command already names the session, and when the
/// name is not a plain word restore can type safely.
fn with_session_name(mut argv: Vec<String>, agent: &str, name: Option<&str>) -> Vec<String> {
    let Some(name) = name.filter(|name| {
        agent == "claude"
            && !name.is_empty()
            && name.len() <= 100
            && name.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'/' | b'-')
            })
    }) else {
        return argv;
    };
    let named = argv
        .iter()
        .any(|arg| arg == "-n" || arg == "--name" || arg.starts_with("--name="));
    if !named {
        argv.push("--name".to_string());
        argv.push(name.to_string());
    }
    argv
}

/// The thread a `codex resume <id>` plan reopens: Codex thread ids are its
/// session ids.
fn codex_resume_thread_id(argv: &[String]) -> Option<String> {
    match argv {
        [program, subcommand, id, ..] if program == "codex" && subcommand == "resume" => {
            Some(id.clone())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn test_app() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        )
    }

    #[tokio::test]
    async fn pending_agent_resume_spacing_survives_events_and_failed_restores() {
        for delay_ms in [100, 250, 0] {
            let config: crate::config::Config = toml::from_str(&format!(
                "[session]\nstartup_per_agent_delay_ms = {delay_ms}"
            ))
            .unwrap();
            let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
            let mut app = App::new(
                &config,
                crate::app::AppPolicy::TEST,
                None,
                api_rx,
                crate::api::EventHub::default(),
            );
            app.state.workspaces = (0..4)
                .map(|_| crate::workspace::Workspace::test_new("restore"))
                .collect();
            app.state.active = Some(0);
            app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
            app.state.ensure_test_terminals();
            let missing = std::env::current_dir()
                .unwrap()
                .join("__missing_resume_cwd__");
            assert!(!missing.exists());
            for terminal in app.state.terminals.values_mut() {
                terminal.cwd = missing.clone();
                terminal.pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
                    agent: "codex".into(),
                    argv: vec!["codex".into()],
                    dedupe_key: terminal.id.to_string(),
                });
            }
            let now = Instant::now();
            app.sync_pending_agent_resume_deadline(now);
            assert!(!app.start_pending_agent_resumes(now, false));
            assert!(app.start_pending_agent_resumes(now, true));
            if delay_ms != 0 {
                let next = now + std::time::Duration::from_millis(delay_ms);
                assert_eq!(
                    app.state
                        .terminals
                        .values()
                        .filter(|t| t.restore_error.is_some())
                        .count(),
                    1
                );
                // Geometry changes clear the wakeup, but must preserve the launch gap.
                app.pending_agent_resume_deadline = None;
                app.sync_pending_agent_resume_deadline(now);
                assert_eq!(app.pending_agent_resume_deadline, Some(next));
                assert!(!app
                    .start_pending_agent_resumes(next - std::time::Duration::from_millis(1), true));
                // A late wakeup must not release every overdue agent in a burst.
                for processed in 2..=4 {
                    let late = now + std::time::Duration::from_secs(processed * 10);
                    assert!(app.start_pending_agent_resumes(late, true));
                    assert_eq!(
                        app.state
                            .terminals
                            .values()
                            .filter(|t| t.restore_error.is_some())
                            .count(),
                        processed as usize
                    );
                }
            }
            assert!(!app.has_pending_agent_resumes());
            // Launched agents are now watched, so only the retry check remains.
            assert_eq!(
                app.pending_agent_resume_deadline,
                app.next_resume_retry_at()
            );
            assert!(app.next_agent_resume_at.is_none());
            assert_eq!(
                app.state
                    .terminals
                    .values()
                    .filter(|t| t.restore_error.is_some())
                    .count(),
                4
            );
        }
    }

    // Upstream (46a50918) drives this with restores that fail on a missing cwd,
    // because there a failed restore counts as progress. In the fork a failed
    // start does not, so the fork's version restores a harmless long-running
    // command and counts started runtimes instead.
    #[cfg(unix)]
    #[tokio::test]
    async fn pending_agent_resume_spacing_survives_events_and_late_wakeups() {
        for delay_ms in [100, 250, 0] {
            let config: crate::config::Config = toml::from_str(&format!(
                "[session]\nstartup_per_agent_delay_ms = {delay_ms}"
            ))
            .unwrap();
            let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
            let mut app = App::new(
                &config,
                crate::app::AppPolicy::TEST,
                None,
                api_rx,
                crate::api::EventHub::default(),
            );
            app.state.workspaces = (0..4)
                .map(|_| crate::workspace::Workspace::test_new("restore"))
                .collect();
            app.state.active = Some(0);
            app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
            app.state.ensure_test_terminals();
            let cwd = std::env::temp_dir();
            for terminal in app.state.terminals.values_mut() {
                terminal.cwd = cwd.clone();
                terminal.pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
                    agent: "codex".into(),
                    argv: long_running_test_argv(),
                    dedupe_key: terminal.id.to_string(),
                });
            }
            let now = Instant::now();
            app.sync_pending_agent_resume_deadline(now);
            assert!(!app.start_pending_agent_resumes(now, false));
            assert!(app.start_pending_agent_resumes(now, true));
            if delay_ms != 0 {
                let next = now + std::time::Duration::from_millis(delay_ms);
                assert_eq!(app.terminal_runtimes.len(), 1);
                // Geometry changes clear the wakeup, but must preserve the launch gap.
                app.pending_agent_resume_deadline = None;
                app.sync_pending_agent_resume_deadline(now);
                assert_eq!(app.pending_agent_resume_deadline, Some(next));
                assert!(!app
                    .start_pending_agent_resumes(next - std::time::Duration::from_millis(1), true));
                // A late wakeup must not release every overdue agent in a burst.
                for processed in 2..=4 {
                    let late = now + std::time::Duration::from_secs(processed * 10);
                    assert!(app.start_pending_agent_resumes(late, true));
                    assert_eq!(app.terminal_runtimes.len(), processed as usize);
                }
            }
            assert!(!app.has_pending_agent_resumes());
            // Launched agents are now watched, so only the retry check remains.
            assert_eq!(
                app.pending_agent_resume_deadline,
                app.next_resume_retry_at()
            );
            assert!(app.next_agent_resume_at.is_none());
            assert_eq!(app.terminal_runtimes.len(), 4);
            for (_, runtime) in app.terminal_runtimes.drain() {
                runtime.shutdown();
            }
        }
    }

    #[cfg(unix)]
    fn long_running_test_argv() -> Vec<String> {
        vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()]
    }

    #[cfg(unix)]
    fn marker_resume_test_argv() -> Vec<String> {
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf '%s' 'restored agent: shell quoted | marker'; sleep 5".into(),
        ]
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_deferred_restore_keeps_session_reference_without_retrying_elsewhere() {
        for missing_shell in [false, true] {
            let mut app = test_app();
            let workspace = crate::workspace::Workspace::test_new("unavailable");
            let pane_id = workspace.tabs[0].root_pane;
            let terminal_id = workspace.terminal_id(pane_id).unwrap().clone();
            app.state.workspaces = vec![workspace];
            app.state.active = Some(0);
            app.state.ensure_test_terminals();
            if missing_shell {
                app.state.default_shell = "__herdr_missing_resume_shell__".into();
            }
            let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
            if !missing_shell {
                terminal.cwd = std::env::current_dir()
                    .unwrap()
                    .join("__herdr_missing_resume_cwd__");
                assert!(!terminal.cwd.exists());
            }
            let session = crate::agent_resume::PersistedAgentSession {
                source: "herdr:codex".into(),
                agent: "codex".into(),
                session_ref: crate::agent_resume::AgentSessionRef::id("resume-test").unwrap(),
            };
            terminal.persisted_agent_session = Some(session.clone());
            terminal.pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
                agent: "codex".into(),
                argv: long_running_test_argv(),
                dedupe_key: "resume-test".into(),
            });
            app.start_pending_agent_resume_for_terminal(&terminal_id, 24, 80, true);
            assert!(app.terminal_runtimes.get(&terminal_id).is_none());
            let terminal = &app.state.terminals[&terminal_id];
            assert!(terminal.pending_agent_resume_plan.is_none());
            assert_eq!(terminal.persisted_agent_session.as_ref(), Some(&session));
            assert!(terminal.restore_error.is_some());
            assert!(!app.has_pending_agent_resumes());
            assert!(!app.start_pending_agent_resume_for_terminal(&terminal_id, 24, 80, true));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pending_agent_resume_waits_for_host_theme_before_launch() {
        let mut app = test_app();
        let workspace = crate::workspace::Workspace::test_new("restored");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
        let pane_infos = workspace.tabs[0]
            .layout
            .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
        app.state.view.pane_infos = pane_infos;
        let terminal = app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist");
        terminal.pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: marker_resume_test_argv(),
            dedupe_key: "herdr:codex\0codex\0Id\0codex-session".into(),
        });

        assert!(!app.start_pending_agent_resumes(Instant::now(), false));
        assert!(app.terminal_runtimes.get(&terminal_id).is_none());

        app.state.host_terminal_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 220,
                g: 220,
                b: 220,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 20,
                g: 20,
                b: 20,
            }),
            ..Default::default()
        };

        assert!(app.start_pending_agent_resumes(Instant::now(), false));
        assert!(app.terminal_runtimes.get(&terminal_id).is_some());
        let terminal = app
            .state
            .terminals
            .get(&terminal_id)
            .expect("terminal should survive launch");
        assert!(terminal.pending_agent_resume_plan.is_none());
        assert!(!terminal.respawn_shell_on_exit);

        let runtime = app
            .terminal_runtimes
            .get(&terminal_id)
            .expect("pending resume should leave a shell runtime");
        let marker = "restored agent: shell quoted | marker";
        for _ in 0..20 {
            if runtime
                .snapshot_history()
                .is_some_and(|text| text.contains(marker))
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(
            runtime
                .snapshot_history()
                .expect("runtime should expose terminal history")
                .contains(marker),
            "deferred restore should inject the resume argv into the restored shell"
        );

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pending_agent_resume_can_launch_after_theme_wait_expires() {
        let mut app = test_app();
        let workspace = crate::workspace::Workspace::test_new("restored");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
        app.state.view.pane_infos = workspace.tabs[0]
            .layout
            .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
        app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        app.state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist")
            .pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: long_running_test_argv(),
            dedupe_key: "herdr:codex\0codex\0Id\0codex-session".into(),
        });

        app.sync_pending_agent_resume_deadline(std::time::Instant::now());
        assert!(!app.start_pending_agent_resumes(Instant::now(), false));
        assert!(app.start_pending_agent_resumes(Instant::now(), true));
        assert!(app.terminal_runtimes.get(&terminal_id).is_some());

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn pending_agent_resume_launches_hidden_panes_with_current_terminal_area() {
        let mut app = test_app();
        let active_workspace = crate::workspace::Workspace::test_new("active");
        let active_pane = active_workspace.tabs[0].root_pane;
        let active_terminal = active_workspace.terminal_id(active_pane).cloned().unwrap();
        let hidden_workspace = crate::workspace::Workspace::test_new("hidden");
        let hidden_pane = hidden_workspace.tabs[0].root_pane;
        let hidden_terminal = hidden_workspace.terminal_id(hidden_pane).cloned().unwrap();
        app.state.view.pane_infos = active_workspace.tabs[0]
            .layout
            .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
        app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
        app.state.workspaces = vec![active_workspace, hidden_workspace];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        app.state.host_terminal_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 220,
                g: 220,
                b: 220,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 20,
                g: 20,
                b: 20,
            }),
            ..Default::default()
        };
        for terminal_id in [&active_terminal, &hidden_terminal] {
            app.state
                .terminals
                .get_mut(terminal_id)
                .expect("test terminal should exist")
                .pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
                agent: "codex".into(),
                argv: long_running_test_argv(),
                dedupe_key: format!("herdr:codex\0codex\0Id\0{terminal_id}"),
            });
        }
        app.pending_agent_resume_deadline =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(1));

        let now = Instant::now();
        assert!(app.start_pending_agent_resumes(now, false));
        assert!(app.terminal_runtimes.get(&active_terminal).is_some());
        assert!(app.terminal_runtimes.get(&hidden_terminal).is_none());
        assert!(!app.start_pending_agent_resumes(now, true));
        assert!(
            app.start_pending_agent_resumes(now + std::time::Duration::from_millis(100), false,)
        );
        assert!(app.terminal_runtimes.get(&hidden_terminal).is_some());
        assert_eq!(
            app.pending_agent_resume_deadline,
            app.next_resume_retry_at(),
            "launched pending resumes leave only the retry check as the wakeup deadline"
        );

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn pending_agent_resume_launches_inactive_tab_panes_with_current_terminal_area() {
        let mut app = test_app();
        let mut workspace = crate::workspace::Workspace::test_new("tabs");
        let active_pane = workspace.tabs[0].root_pane;
        let inactive_tab = workspace.test_add_tab(Some("agents"));
        let inactive_pane = workspace.tabs[inactive_tab].root_pane;
        let inactive_terminal = workspace.tabs[inactive_tab]
            .terminal_id(inactive_pane)
            .cloned()
            .unwrap();
        app.state.view.pane_infos = workspace.tabs[0]
            .layout
            .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
        app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        assert!(app
            .state
            .workspaces
            .first()
            .and_then(|ws| ws.tabs[0].terminal_id(active_pane))
            .is_some());
        app.state.host_terminal_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 220,
                g: 220,
                b: 220,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 20,
                g: 20,
                b: 20,
            }),
            ..Default::default()
        };
        app.state
            .terminals
            .get_mut(&inactive_terminal)
            .expect("inactive tab terminal should exist")
            .pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: long_running_test_argv(),
            dedupe_key: "herdr:codex\0codex\0Id\0inactive-tab-session".into(),
        });

        assert!(app.start_pending_agent_resumes(Instant::now(), false));
        assert!(app.terminal_runtimes.get(&inactive_terminal).is_some());
        assert!(
            app.state
                .terminals
                .get(&inactive_terminal)
                .expect("inactive tab terminal should still exist")
                .pending_agent_resume_plan
                .is_none(),
            "inactive tab restored panes should not wait for tab focus"
        );

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn pending_agent_resume_launches_zoom_hidden_active_tab_panes() {
        let mut app = test_app();
        let mut workspace = crate::workspace::Workspace::test_new("zoomed");
        let hidden_pane = workspace.tabs[0].root_pane;
        let visible_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
        workspace.tabs[0].zoomed = true;
        let hidden_terminal = workspace.terminal_id(hidden_pane).cloned().unwrap();
        app.state.view.pane_infos = vec![crate::layout::PaneInfo {
            id: visible_pane,
            rect: ratatui::layout::Rect::new(0, 0, 100, 30),
            inner_rect: ratatui::layout::Rect::new(1, 1, 98, 28),
            scrollbar_rect: None,
            borders: ratatui::widgets::Borders::ALL,
            is_focused: true,
        }];
        app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        app.state.host_terminal_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 220,
                g: 220,
                b: 220,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 20,
                g: 20,
                b: 20,
            }),
            ..Default::default()
        };
        app.state
            .terminals
            .get_mut(&hidden_terminal)
            .expect("hidden zoom pane terminal should exist")
            .pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: long_running_test_argv(),
            dedupe_key: "herdr:codex\0codex\0Id\0zoom-hidden-session".into(),
        });

        assert!(app.start_pending_agent_resumes(Instant::now(), false));
        assert!(app.terminal_runtimes.get(&hidden_terminal).is_some());
        assert!(
            app.state
                .terminals
                .get(&hidden_terminal)
                .expect("hidden zoom pane terminal should still exist")
                .pending_agent_resume_plan
                .is_none(),
            "zoom-hidden restored panes should not wait for pane focus"
        );

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn pending_agent_resume_uses_current_terminal_area_for_background_panes() {
        let mut app = test_app();
        let previous_workspace = crate::workspace::Workspace::test_new("previous");
        let previous_pane = previous_workspace.tabs[0].root_pane;
        let previous_terminal = previous_workspace
            .terminal_id(previous_pane)
            .cloned()
            .unwrap();
        let current_workspace = crate::workspace::Workspace::test_new("current");
        app.state.view.pane_infos = previous_workspace.tabs[0]
            .layout
            .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
        app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 80, 24);
        app.state.workspaces = vec![previous_workspace, current_workspace];
        app.state.active = Some(1);
        app.state.ensure_test_terminals();
        app.state.host_terminal_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 220,
                g: 220,
                b: 220,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 20,
                g: 20,
                b: 20,
            }),
            ..Default::default()
        };
        app.state
            .terminals
            .get_mut(&previous_terminal)
            .expect("test terminal should exist")
            .pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: long_running_test_argv(),
            dedupe_key: "herdr:codex\0codex\0Id\0codex-session".into(),
        });

        app.sync_pending_agent_resume_deadline(std::time::Instant::now());
        assert!(app.pending_agent_resume_deadline.is_some());
        assert!(app.start_pending_agent_resumes(Instant::now(), false));
        assert!(app.terminal_runtimes.get(&previous_terminal).is_some());
        assert!(
            app.state
                .terminals
                .get(&previous_terminal)
                .expect("previous terminal should still exist")
                .pending_agent_resume_plan
                .is_none(),
            "background restored panes should not wait for focus once terminal area is known"
        );

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pending_agent_resume_launches_with_inner_rect_size() {
        let mut app = test_app();
        let mut workspace = crate::workspace::Workspace::test_new("split");
        let pane_id = workspace.test_split(ratatui::layout::Direction::Horizontal);
        let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
        app.state.view.pane_infos = vec![crate::layout::PaneInfo {
            id: pane_id,
            rect: ratatui::layout::Rect::new(0, 0, 100, 30),
            inner_rect: ratatui::layout::Rect::new(1, 1, 98, 28),
            scrollbar_rect: None,
            borders: ratatui::widgets::Borders::ALL,
            is_focused: true,
        }];
        app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        app.state.host_terminal_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 220,
                g: 220,
                b: 220,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 20,
                g: 20,
                b: 20,
            }),
            ..Default::default()
        };
        app.state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist")
            .pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: long_running_test_argv(),
            dedupe_key: "herdr:codex\0codex\0Id\0codex-session".into(),
        });

        assert!(app.start_pending_agent_resumes(Instant::now(), false));
        assert_eq!(
            app.terminal_runtimes
                .get(&terminal_id)
                .expect("pending resume should launch")
                .current_size(),
            (28, 98)
        );

        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    #[cfg(unix)]
    #[test]
    fn codex_resume_goes_to_the_daemon_with_the_pane_cwd() {
        let plan = crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: vec!["codex".into(), "resume".into(), "thread-1".into()],
            dedupe_key: "k".into(),
        };
        let on = crate::codex_app_server::CodexAppServer::from_config(
            &crate::config::CodexAgentConfig {
                app_server: true,
                app_server_socket: "/run/codex.sock".into(),
                name_threads: true,
            },
        );
        assert_eq!(
            super::resume_argv_with(&plan, &on, std::path::Path::new("/repo"), |_| true),
            [
                "codex",
                "resume",
                "thread-1",
                "--remote",
                "unix:///run/codex.sock",
                "-C",
                "/repo"
            ]
        );
        assert_eq!(
            super::resume_argv(&plan, &Default::default(), std::path::Path::new("/repo")),
            ["codex", "resume", "thread-1"]
        );
        assert_eq!(
            super::codex_resume_thread_id(&plan.argv).as_deref(),
            Some("thread-1")
        );
    }

    /// Fork issue 134: the daemon socket is gone after a reboot, so the resume
    /// must not type `--remote` for it.
    #[cfg(unix)]
    #[test]
    fn codex_resume_drops_the_daemon_arguments_when_the_socket_is_gone() {
        let on = crate::codex_app_server::CodexAppServer::from_config(
            &crate::config::CodexAgentConfig {
                app_server: true,
                app_server_socket: "/run/codex.sock".into(),
                name_threads: true,
            },
        );
        let plan = |argv: &[&str]| crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: argv.iter().map(|word| word.to_string()).collect(),
            dedupe_key: "k".into(),
        };
        let repo = std::path::Path::new("/repo");
        let gone = |_: &std::path::Path| false;
        let up = |path: &std::path::Path| path == std::path::Path::new("/run/codex.sock");

        // The socket missing: a plain local resume.
        assert_eq!(
            super::resume_argv_with(&plan(&["codex", "resume", "t1"]), &on, repo, gone),
            ["codex", "resume", "t1"]
        );
        // The socket there: the daemon arguments, as before.
        assert_eq!(
            super::resume_argv_with(&plan(&["codex", "resume", "t1"]), &on, repo, up),
            [
                "codex",
                "resume",
                "t1",
                "--remote",
                "unix:///run/codex.sock",
                "-C",
                "/repo"
            ]
        );
        // A `--remote` the plan carried to a missing socket goes, in both
        // spellings; a daemon-less remote and the rest of the flags stay.
        assert_eq!(
            super::resume_argv_with(
                &plan(&[
                    "codex",
                    "resume",
                    "t1",
                    "--remote",
                    "unix:///old.sock",
                    "-m",
                    "x"
                ]),
                &Default::default(),
                repo,
                gone
            ),
            ["codex", "resume", "t1", "-m", "x"]
        );
        assert_eq!(
            super::resume_argv_with(
                &plan(&["codex", "--remote=unix:///old.sock", "resume", "t1"]),
                &Default::default(),
                repo,
                gone
            ),
            ["codex", "resume", "t1"]
        );
        assert_eq!(
            super::resume_argv_with(
                &plan(&["codex", "resume", "t1", "--remote", "ws://host:1"]),
                &Default::default(),
                repo,
                gone
            ),
            ["codex", "resume", "t1", "--remote", "ws://host:1"]
        );
    }

    /// Fork issue 136: Claude Code shows the session name again after a restore.
    #[test]
    fn a_claude_resume_carries_the_pane_name_as_the_session_name() {
        let base: Vec<String> = ["claude", "--resume", "s1"].map(String::from).to_vec();
        assert_eq!(
            with_session_name(base.clone(), "claude", Some("cchv-helper")),
            ["claude", "--resume", "s1", "--name", "cchv-helper"]
        );
        assert_eq!(with_session_name(base.clone(), "claude", None), base);
        assert_eq!(
            with_session_name(base.clone(), "claude", Some("it's odd")),
            base,
            "a name restore cannot type safely is left out"
        );
        assert_eq!(with_session_name(base.clone(), "codex", Some("x")), base);
        let named: Vec<String> = ["claude", "--resume", "s1", "--name", "mine"]
            .map(String::from)
            .to_vec();
        assert_eq!(with_session_name(named.clone(), "claude", Some("x")), named);
    }

    #[cfg(unix)]
    #[test]
    fn other_agents_resume_without_codex_arguments() {
        let plan = crate::agent_resume::AgentResumePlan {
            agent: "claude".into(),
            argv: vec!["claude".into(), "--resume".into(), "s".into()],
            dedupe_key: "k".into(),
        };
        let on = crate::codex_app_server::CodexAppServer::from_config(
            &crate::config::CodexAgentConfig {
                app_server: true,
                app_server_socket: "/run/codex.sock".into(),
                name_threads: true,
            },
        );
        assert_eq!(
            super::resume_argv(&plan, &on, std::path::Path::new("/repo")),
            ["claude", "--resume", "s"]
        );
    }

    #[test]
    fn claude_reported_resume_is_typed_with_its_mode_model_and_effort() {
        let argv: Vec<String> = [
            "claude",
            "--resume",
            "4f1c2d3e-aaaa-bbbb-cccc-0123456789ab",
            "--model",
            "claude-opus-5-5[1m]",
            "--effort",
            "xhigh",
            "--allow-dangerously-skip-permissions",
            "--permission-mode",
            "auto",
        ]
        .map(String::from)
        .into();
        assert_eq!(
            shell_command_from_argv(&argv).as_deref(),
            Some(
                "claude --resume 4f1c2d3e-aaaa-bbbb-cccc-0123456789ab --model 'claude-opus-5-5[1m]' \
                 --effort xhigh --allow-dangerously-skip-permissions --permission-mode auto"
            )
        );
    }

    #[test]
    fn shell_command_from_argv_quotes_resume_arguments() {
        let argv = vec![
            "claude".to_string(),
            "--resume".to_string(),
            "session with ' quote".to_string(),
        ];

        assert_eq!(
            shell_command_from_argv(&argv).as_deref(),
            Some("claude --resume 'session with '\\'' quote'")
        );
        assert_eq!(shell_command_from_argv(&[]), None);
    }

    /// Fork issue 201: the daemon refuses a resume that sets the sandbox or
    /// the approval policy, and without them it would apply its own, wider,
    /// default. Such a pane resumes locally with its flags.
    #[cfg(unix)]
    #[test]
    fn codex_resume_with_permission_flags_stays_local_and_keeps_them() {
        let on = crate::codex_app_server::CodexAppServer::from_config(
            &crate::config::CodexAgentConfig {
                app_server: true,
                app_server_socket: "/run/codex.sock".into(),
                name_threads: true,
            },
        );
        let plan = |argv: &[&str]| crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: argv.iter().map(|word| word.to_string()).collect(),
            dedupe_key: "k".into(),
        };
        let repo = std::path::Path::new("/repo");
        let up = |_: &std::path::Path| true;
        let resume = |argv: &[&str]| super::resume_argv_with(&plan(argv), &on, repo, up);

        assert_eq!(
            resume(&["codex", "resume", "t1", "-s", "read-only", "-m", "gpt-x"]),
            ["codex", "resume", "t1", "-s", "read-only", "-m", "gpt-x"]
        );
        for flags in [
            &["--sandbox", "workspace-write"][..],
            &["--sandbox=read-only"],
            &["-a", "never"],
            &["--ask-for-approval=on-request"],
            &["--full-auto"],
            &["--dangerously-bypass-approvals-and-sandbox"],
            &["-c", "sandbox_mode=\"read-only\""],
            &["--config", "approval_policy=never"],
            &["--config=sandbox_workspace_write.network_access=true"],
        ] {
            let mut argv = vec!["codex", "resume", "t1"];
            argv.extend_from_slice(flags);
            assert_eq!(resume(&argv), argv, "{flags:?}");
        }
        // A `--remote` the plan itself carries goes too, in either spelling.
        assert_eq!(
            resume(&[
                "codex",
                "resume",
                "t1",
                "--remote",
                "unix:///run/codex.sock",
                "-s",
                "read-only"
            ]),
            ["codex", "resume", "t1", "-s", "read-only"]
        );
        assert_eq!(
            resume(&["codex", "resume", "t1", "--remote=ws://h:1", "-a", "never"]),
            ["codex", "resume", "t1", "-a", "never"]
        );
        // Other settings are not permission overrides: still the daemon.
        assert_eq!(
            resume(&["codex", "resume", "t1", "-c", "model_reasoning_effort=high"]),
            [
                "codex",
                "resume",
                "t1",
                "-c",
                "model_reasoning_effort=high",
                "--remote",
                "unix:///run/codex.sock",
                "-C",
                "/repo"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn codex_resume_with_permission_flags_is_unchanged_without_the_daemon() {
        let plan = crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: ["codex", "resume", "t1", "-s", "read-only", "-m", "gpt-x"]
                .map(String::from)
                .to_vec(),
            dedupe_key: "k".into(),
        };
        assert_eq!(
            super::resume_argv_with(
                &plan,
                &Default::default(),
                std::path::Path::new("/repo"),
                |_| true
            ),
            plan.argv
        );
    }
}
