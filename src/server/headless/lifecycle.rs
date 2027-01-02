use super::*;

const LIVE_HANDOFF_RESPONSE_WRITE_TIMEOUT: Duration = Duration::from_secs(6);
/// How long the old server waits for its task store to let go before it gives
/// up the handoff.
#[cfg(unix)]
const TASK_STORE_QUIESCE_TIMEOUT: Duration = Duration::from_secs(5);

/// How often a failed handoff's rollback tries to bind the public sockets again.
#[cfg(unix)]
const SOCKET_RESTORE_RETRY_INTERVAL: Duration = Duration::from_secs(2);
/// How long the rollback keeps trying before it stops the server so the
/// session is saved and the lock released (fork issue 415).
#[cfg(unix)]
const SOCKET_RESTORE_GIVE_UP_AFTER: Duration = Duration::from_secs(60);

/// What the main loop does next about sockets a failed handoff could not restore.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SocketRestoreStep {
    Wait,
    TryNow,
    GiveUp,
}

/// A failed handoff took the public sockets away and could not put them back:
/// the loop retries on a timer, then stops the server in an orderly way.
#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
pub(super) struct SocketRestoreRetry {
    deadline: Instant,
    next_try: Instant,
    logged: bool,
}

#[cfg(unix)]
impl SocketRestoreRetry {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            deadline: now + SOCKET_RESTORE_GIVE_UP_AFTER,
            next_try: now + SOCKET_RESTORE_RETRY_INTERVAL,
            logged: false,
        }
    }

    pub(super) fn step(&self, now: Instant) -> SocketRestoreStep {
        if now >= self.deadline {
            SocketRestoreStep::GiveUp
        } else if now >= self.next_try {
            SocketRestoreStep::TryNow
        } else {
            SocketRestoreStep::Wait
        }
    }
}

pub(super) fn wait_for_live_handoff_response_write(
    response_write_complete: Option<std::sync::mpsc::Receiver<()>>,
) {
    let Some(response_write_complete) = response_write_complete else {
        return;
    };

    match response_write_complete.recv_timeout(LIVE_HANDOFF_RESPONSE_WRITE_TIMEOUT) {
        Ok(()) => {}
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            warn!("timed out waiting for live handoff response write; old server exiting");
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            warn!("live handoff response writer disconnected; old server exiting");
        }
    }
}

/// Names the popup's program for the refusal: its launch command, else the
/// plugin that opened it.
#[cfg(unix)]
fn popup_description(
    state: &crate::app::state::AppState,
    popup: &crate::app::state::PopupPaneState,
) -> String {
    let program = state
        .terminals
        .get(&popup.terminal_id)
        .and_then(|terminal| terminal.launch_argv.as_ref())
        .map(|argv| argv.join(" "))
        .filter(|command| !command.is_empty());
    match (program, popup.plugin_id.as_deref()) {
        (Some(command), _) => format!("running `{command}`"),
        (None, Some(plugin)) => format!("opened by plugin {plugin}"),
        (None, None) => "running a program".to_string(),
    }
}

impl HeadlessServer {
    #[cfg(unix)]
    pub(super) fn perform_live_handoff(
        &mut self,
        params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        info!("starting live handoff");
        // A program the resume worker is starting would land after the
        // snapshot, beside the next server's own start (security review M3,
        // Sol H8). A suspended pane needs no wait: the snapshot carries its
        // old program, and the next server keeps it suspended while that may
        // run (fork issue 369).
        let launches = self.app.resume_queue.launches();
        if launches > 0 {
            self.handoff_in_progress = false;
            return Err(io::Error::other(format!(
                "{launches} pane(s) are starting their programs again; try the handoff once they land"
            )));
        }
        // A move waits on its agent's stop: the agent is signalled already,
        // and a server that took over now would find a bare shell with no
        // resume (fork issue 302).
        let moving = self.app.idle_moves.len();
        if moving > 0 {
            self.handoff_in_progress = false;
            return Err(io::Error::other(format!(
                "{moving} pane(s) are being moved; retry once they land"
            )));
        }
        // A closed pane's program that still ends would be an orphan to the
        // next server. It takes a moment, unless herdr-core hangs.
        let closing = self.app.pane_closes.all().wait(Duration::from_secs(1));
        if closing > 0 {
            self.handoff_in_progress = false;
            return Err(io::Error::other(format!(
                "{closing} closed pane(s) are still ending their programs; retry once they have"
            )));
        }
        // An open popup is outside the manifest: it has no pane in any tab, so
        // no fd is passed and the commit drops its runtime, which ends the
        // program (fork issue 445). Refuse unless the caller forces it.
        if let Some(popup) = self.app.state.popup_pane.as_ref() {
            let what = popup_description(&self.app.state, popup);
            if params.force {
                warn!(popup = %what, "live handoff forced with a popup open; its program will end");
            } else {
                self.handoff_in_progress = false;
                return Err(io::Error::other(format!(
                    "a popup is open ({what}); a handoff would end its program. Close it and retry, or pass --force to hand off anyway"
                )));
            }
        }
        if let Some(popup) = self.app.state.hidden_popup.as_ref() {
            let what = self.app.hidden_popup_program(popup);
            if params.force {
                warn!(popup = %what, "live handoff forced with a hidden terminal; it will end");
            } else {
                self.handoff_in_progress = false;
                return Err(io::Error::other(format!(
                    "a hidden terminal is open ({what}), show it with its key and close it, or run `{} popup close --hidden`",
                    crate::build_info::program_name()
                )));
            }
        }
        // The spare is in no manifest either, and nobody has seen it. It ends
        // here; a handoff that fails leaves a new one due.
        self.app.renew_spare(crate::app::spare::START_AFTER);
        let import_exe = params.import_exe.as_deref().map(std::path::PathBuf::from);
        // A target from before batched descriptors takes them in one message.
        // Refuse a session too big for that now, before anything is paused.
        let import_target = crate::server::handoff::probe_import_target(import_exe.as_deref());
        let importer_batches = import_target.batches;
        if !importer_batches {
            let panes = self
                .app
                .state
                .workspaces
                .iter()
                .flat_map(|ws| ws.tabs.iter())
                .map(|tab| tab.panes.len())
                .sum();
            crate::server::handoff::check_single_message_fits(panes)?;
        }
        let socket_path = crate::server::handoff::handoff_socket_path();
        let token = match crate::platform::random_token() {
            Ok(token) => token,
            Err(err) => {
                self.handoff_in_progress = false;
                return Err(err);
            }
        };
        let listener = match crate::server::handoff::bind_listener(&socket_path) {
            Ok(listener) => listener,
            Err(err) => {
                self.handoff_in_progress = false;
                return Err(err);
            }
        };

        let mut pane_by_terminal = HashMap::new();
        for ws in &self.app.state.workspaces {
            for tab in &ws.tabs {
                for (pane_id, pane) in &tab.panes {
                    pane_by_terminal.insert(pane.attached_terminal_id.clone(), pane_id.raw());
                }
            }
        }

        self.handoff_in_progress = true;
        // Taken before the clients go: the importing server keeps panes at this
        // size until one reattaches.
        let export_size = self.effective_size;
        self.disconnect_all_clients_for_handoff();
        let _ = reject_pending_client_connections(&self.client_listener);

        let mut paused_terminal_ids = Vec::new();
        for terminal_id in pane_by_terminal.keys() {
            if let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) {
                if let Err(err) = runtime.pause_handoff_reader(Duration::from_secs(2)) {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(err);
                }
                paused_terminal_ids.push(terminal_id.clone());
            }
        }

        let mut snapshot = crate::persist::capture(
            &self.app.state.workspaces,
            &self.app.state.terminals,
            &self.app.terminal_runtimes,
            self.app.state.active,
            self.app.state.selected,
            self.app.state.last_client_size,
        );
        // The importer restores the ids moves left behind as a session file
        // does, and a core pane whose terminal is still labelled for one of
        // them attaches to it (fork issue 347).
        crate::persist::record_former_public_ids(
            &mut snapshot,
            &self.app.state.workspaces,
            &self.app.state.public_pane_id_aliases,
        );

        let mut handoff_entries = Vec::new();
        for (terminal_id, runtime) in self.app.terminal_runtimes.iter() {
            let Some(pane_id) = pane_by_terminal.get(terminal_id).copied() else {
                continue;
            };
            // A herdr-core pane has no fd to hand over: it rides in the
            // snapshot's `core_terminal`, and the next server attaches to it
            // (core-backend D10). Left out here, before any fd is duplicated,
            // so the manifest's panes and the fd list still match (R1).
            if runtime.core_terminal().is_some() {
                continue;
            }
            let mut handoff_runtime = runtime.handoff_runtime_state(pane_id);
            let terminal = self.app.state.terminals.get(terminal_id);
            if let Some(terminal) = terminal {
                handoff_runtime.program_status =
                    terminal.handoff_program_status(runtime.latest_program_status_report());
            }
            let has_agent_session =
                terminal.is_some_and(|terminal| terminal.persisted_agent_session.is_some());
            if !has_agent_session {
                handoff_runtime.initial_history_ansi = runtime.handoff_history_ansi();
            }
            if let Some(terminal) = terminal {
                if let Some(agent) = terminal.effective_known_agent() {
                    handoff_runtime.agent = Some(crate::detect::agent_label(agent).to_string());
                    handoff_runtime.agent_state =
                        crate::handoff_runtime::handoff_agent_state_label(terminal.state)
                            .map(str::to_string);
                }
                handoff_runtime.hook_agent_state = terminal.handoff_agent_state();
            }
            handoff_runtime.unseen = self
                .app
                .state
                .pane_is_unseen(crate::layout::PaneId::from_raw(pane_id));
            handoff_entries.push((terminal_id.clone(), handoff_runtime));
        }

        let panes = handoff_entries
            .iter()
            .map(|(_, runtime)| runtime.clone())
            .collect();
        let mut manifest = crate::server::handoff::manifest_for(
            snapshot,
            panes,
            params.expected_protocol,
            params.expected_version,
            self.api_window_title.clone(),
            Some(export_size),
            self.host_shutdown_intent.get(),
        );
        // The session lock goes to the importer with the panes, so it is
        // held all through the handoff (fork issue 319).
        let server_lock = crate::server::instance_lock::held_fd();
        manifest.server_lock = server_lock.is_some();
        let mut import_server = match crate::server::handoff::spawn_handoff_import(
            import_exe.as_deref(),
            import_target,
            &socket_path,
            &token,
        ) {
            Ok(server) => server,
            Err(err) => {
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(err);
            }
        };
        info!(pid = ?import_server.pid(), socket = %socket_path.display(), "spawned handoff import server");

        let mut fds = Vec::new();
        let duplicate_result = (|| {
            for (terminal_id, _) in &handoff_entries {
                let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) else {
                    continue;
                };
                fds.push(runtime.duplicate_handoff_fd()?);
            }
            Ok::<(), io::Error>(())
        })();
        if let Err(err) = duplicate_result {
            for fd in fds {
                let _ = unsafe { libc::close(fd) };
            }
            crate::server::handoff::cleanup_failed_import_server(import_server);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        let (mut stream, validated) = match crate::server::handoff::accept_and_validate_on(
            listener,
            &socket_path,
            &token,
            &manifest,
            importer_batches,
        ) {
            Ok(validated) => {
                import_server =
                    import_server.with_peer(crate::server::handoff::HandoffPeer::of(&validated.0));
                info!(pid = ?import_server.pid(), "handoff import server connected");
                validated
            }
            Err(err) => {
                for fd in fds {
                    let _ = unsafe { libc::close(fd) };
                }
                crate::server::handoff::cleanup_failed_import_server(import_server);
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(err);
            }
        };

        let send_result = crate::server::handoff::send_fds_and_wait_restored(
            &mut stream,
            &fds,
            validated.transport,
            server_lock.filter(|_| validated.takes_server_lock),
        );
        for fd in fds {
            let _ = unsafe { libc::close(fd) };
        }
        if let Err(err) = send_result {
            crate::server::handoff::cleanup_failed_import_server(import_server);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        if let Some(api_server) = &self.api_server {
            let _ = api_server.remove_socket_file_if_owned();
        } else {
            let _ = std::fs::remove_file(crate::api::socket_path());
        }
        let _ = remove_socket_file_if_owned(&self.client_socket_path, &self.client_socket_identity);
        if let Err(err) = crate::server::handoff::wait_ready(&mut stream) {
            crate::server::handoff::cleanup_failed_import_server(import_server);
            match self.wait_then_restore_public_sockets_after_failed_handoff() {
                Ok(()) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                }
                Err(restore_err) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    self.socket_restore_retry = Some(SocketRestoreRetry::new(Instant::now()));
                    return Err(io::Error::other(format!(
                        "handoff replacement server did not become ready: {err}; old server could not restore public sockets: {restore_err}"
                    )));
                }
            }
            return Err(io::Error::other(format!(
                "handoff replacement server did not become ready: {err}"
            )));
        }
        // The replacement opens the task store only after it hears "committed",
        // so the old server lets go of it first. If that, or the commit, fails
        // the old server goes on and takes its store back.
        let commit_result = if !self.app.quiesce_task_store(TASK_STORE_QUIESCE_TIMEOUT) {
            Err(io::Error::other("the task store did not stop in time"))
        } else if cfg!(debug_assertions)
            && std::env::var_os("HERDR_TEST_HANDOFF_COMMIT_FAIL").is_some()
        {
            // Test-only fault injection; release builds never read it.
            Err(io::Error::other("test handoff commit failure"))
        } else {
            crate::server::handoff::report_committed(&mut stream)
        };
        if let Err(err) = commit_result {
            self.app.start_task_store();
            crate::server::handoff::cleanup_failed_import_server(import_server);
            match self.wait_then_restore_public_sockets_after_failed_handoff() {
                Ok(()) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                }
                Err(restore_err) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    self.socket_restore_retry = Some(SocketRestoreRetry::new(Instant::now()));
                    return Err(io::Error::other(format!(
                        "handoff replacement server was ready, but commit failed: {err}; old server could not restore public sockets: {restore_err}"
                    )));
                }
            }
            return Err(err);
        }

        for (terminal_id, runtime) in self.app.terminal_runtimes.drain_for_handoff() {
            if !pane_by_terminal.contains_key(&terminal_id) {
                continue;
            }
            debug!(terminal = %terminal_id, "preserving pane runtime for handoff");
            runtime.preserve_for_handoff();
        }
        crate::server::handoff::wait_owned_ack(&mut stream);

        Ok(())
    }

    pub(super) fn finish_live_handoff_shutdown(&mut self) {
        self.shutting_down = true;
        self.app.state.should_quit = true;
        self.app.policy.persist_session = false;
        info!("live handoff completed; old server exiting");
    }

    #[cfg(not(unix))]
    pub(super) fn perform_live_handoff(
        &mut self,
        _params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        Err(io::Error::other("live handoff is only supported on Unix"))
    }

    #[cfg(unix)]
    fn restore_public_sockets_after_failed_handoff(&mut self) -> io::Result<()> {
        let api_tx = self
            .api_tx
            .clone()
            .ok_or_else(|| io::Error::other("cannot restore api socket without api sender"))?;
        let api_server = api::start_server_with_stop_control(
            api_tx,
            self.app.event_hub.clone(),
            self.server_stop.clone(),
        )?;

        let client_path = client_socket_path();
        prepare_socket_path(&client_path)?;
        let listener = bind_local_listener(&client_path)?;
        restrict_socket_permissions(&client_path)?;
        let client_socket_identity = socket_file_identity(&client_path)?;
        listener.set_nonblocking(ListenerNonblockingMode::Accept)?;

        self.api_server = Some(api_server);
        self.client_listener = listener;
        self.client_socket_path = client_path;
        self.client_socket_identity = client_socket_identity;
        Ok(())
    }

    /// The old server stops saving once it hands off, so whatever it had not
    /// saved yet (it waits up to the save debounce) is saved from here at once.
    /// The manifest carries no save intent, so this is unconditional (fork
    /// issue 416).
    #[cfg(unix)]
    pub(super) fn schedule_save_after_handoff_import(&mut self) {
        self.app.state.mark_session_dirty_urgent();
    }

    /// Main-loop tick for sockets a failed handoff could not restore.
    #[cfg(unix)]
    pub(super) fn tick_socket_restore(&mut self, now: Instant) {
        self.tick_socket_restore_with(now, Self::restore_public_sockets_after_failed_handoff);
    }

    #[cfg(unix)]
    pub(super) fn tick_socket_restore_with(
        &mut self,
        now: Instant,
        restore: impl FnOnce(&mut Self) -> io::Result<()>,
    ) {
        let Some(mut retry) = self.socket_restore_retry else {
            return;
        };
        match retry.step(now) {
            SocketRestoreStep::Wait => {}
            SocketRestoreStep::TryNow => match restore(self) {
                Ok(()) => {
                    info!("public sockets restored after the failed handoff");
                    self.socket_restore_retry = None;
                }
                Err(err) => {
                    if !retry.logged {
                        warn!(err = %err, "cannot restore public sockets after the failed handoff; retrying");
                        retry.logged = true;
                    }
                    retry.next_try = now + SOCKET_RESTORE_RETRY_INTERVAL;
                    self.socket_restore_retry = Some(retry);
                }
            },
            SocketRestoreStep::GiveUp => {
                tracing::error!(
                    "public sockets could not be restored after the failed handoff; stopping so the session is saved and the lock released"
                );
                self.socket_restore_retry = None;
                self.server_stop
                    .request(ShutdownReason::HandoffRollbackFailed);
            }
        }
    }

    #[cfg(unix)]
    fn wait_then_restore_public_sockets_after_failed_handoff(&mut self) -> io::Result<()> {
        let timeout = crate::server::handoff::COMMIT_TIMEOUT + Duration::from_secs(2);
        wait_for_old_public_sockets_to_close(timeout)?;
        self.restore_public_sockets_after_failed_handoff()
    }

    #[cfg(unix)]
    fn rollback_handoff_before_commit(
        &mut self,
        socket_path: &Path,
        paused_terminal_ids: &[crate::terminal::TerminalId],
    ) {
        for terminal_id in paused_terminal_ids {
            if let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) {
                runtime.set_handoff_reader_paused(false);
            }
        }
        self.handoff_in_progress = false;
        let _ = std::fs::remove_file(socket_path);
    }

    /// Initiates graceful shutdown.
    pub(super) fn initiate_shutdown(&mut self) {
        if self.shutting_down {
            return;
        }
        let reason = if self.host_shutdown_requested.load(Ordering::Acquire) {
            ShutdownReason::HostShutdown
        } else {
            self.server_stop
                .take_reason()
                .unwrap_or(ShutdownReason::Unknown)
        };
        info!(%reason, "server shutdown initiated");
        self.shutting_down = true;
        // A restart's clients wait for the next server and attach to it, the way
        // they follow a live handoff; every app client since fork issue 94 does
        // (fork issue 227).
        let restart = matches!(reason, ShutdownReason::ApiRestart { .. });
        if restart {
            self.client_shutdown_reason = crate::protocol::LIVE_HANDOFF_SHUTDOWN_REASON;
        }
        self.app.keep_core_programs_for_stop(restart);

        // Clear client-local host graphics, then send ServerShutdown to all connected clients.
        let shutdown_msg = ServerMessage::ServerShutdown {
            reason: Some(self.client_shutdown_reason.to_owned()),
        };
        self.send_to_all_clients(shutdown_msg);

        // Give client writer threads a moment to flush the shutdown message.
        // A short sleep ensures the message is written to the socket before
        // we close the connections.
        std::thread::sleep(Duration::from_millis(50));

        // Signal the main loop to exit.
        self.should_quit.store(true, Ordering::Release);
        self.app.state.should_quit = true;
    }

    /// Completes the shutdown sequence: send ServerShutdown to clients,
    /// close client connections, remove socket files, and clean up.
    pub(super) async fn complete_shutdown(&mut self) -> io::Result<()> {
        info!("completing server shutdown");
        self.reject_late_client_connections().await;

        // Send ServerShutdown to all remaining clients.
        if !self.clients.is_empty() {
            let shutdown_msg = ServerMessage::ServerShutdown {
                reason: Some(self.client_shutdown_reason.to_owned()),
            };
            self.send_to_all_clients(shutdown_msg);

            // Give writer threads a moment to flush before closing.
            std::thread::sleep(Duration::from_millis(50));
        }

        // Reject only the requests already queued when shutdown reached cleanup.
        self.app.answer_idle_moves_for_shutdown();
        self.reject_queued_api_requests_for_shutdown();

        // Close all client connections.
        let staged_files = self
            .clients
            .drain()
            .flat_map(|(_, client)| client.staged_clipboard_files)
            .collect::<Vec<_>>();
        crate::server::clipboard_image::remove_files(staged_files);

        // Remove socket files.
        self.cleanup_sockets()?;

        Ok(())
    }

    /// Removes socket files created by the server.
    pub(super) fn cleanup_sockets(&self) -> io::Result<()> {
        if let Err(err) =
            remove_socket_file_if_owned(&self.client_socket_path, &self.client_socket_identity)
        {
            if err.kind() != io::ErrorKind::NotFound {
                warn!(
                    path = %self.client_socket_path.display(),
                    err = %err,
                    "failed to remove client socket on shutdown"
                );
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(super) fn wait_for_old_public_sockets_to_close(timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let api_socket = api::socket_path();
    let client_socket = client_socket_path();
    while Instant::now() < deadline {
        let api_open = api_socket.exists() && crate::ipc::connect_local_stream(&api_socket).is_ok();
        let client_open =
            client_socket.exists() && crate::ipc::connect_local_stream(&client_socket).is_ok();
        if !api_open && !client_open {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "old server sockets did not close before handoff import bind",
    ))
}
