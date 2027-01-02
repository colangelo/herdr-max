//! herdr-core terminals after a restore (openspec/changes/core-backend, D10),
//! and panes that wait for a core that did not answer
//! (openspec/changes/archive/2026-11-22-core-phase3, D1b).

use std::time::{Duration, Instant};

use tracing::warn;

use super::state::{ToastKind, ToastNotification};
use super::App;
use crate::layout::PaneId;

/// How often panes waiting for Herdr Core look for it again (D1b).
const CORE_WAITING_RETRY: Duration = Duration::from_secs(10);

impl App {
    /// D10 "Orphans": live core terminals labelled for this session that no
    /// restored pane attached to stay running (they may hold an agent's
    /// work), each logged at warn and all named in one notice.
    pub(crate) fn report_unclaimed_core_terminals(&mut self) {
        let unclaimed = self.unclaimed_core_terminals();
        if unclaimed.is_empty() {
            return;
        }
        for terminal in &unclaimed {
            warn!(
                address = %terminal.address,
                pane_id = terminal.pane_id.as_deref().unwrap_or("-"),
                session = %terminal.session,
                "herdr-core terminal of this session has no pane; left running"
            );
        }
        let previous = self.state.toast.clone();
        self.state.post_notification(ToastNotification {
            kind: ToastKind::NeedsAttention,
            title: format!(
                "{} herdr-core program{} without a pane",
                unclaimed.len(),
                if unclaimed.len() == 1 { "" } else { "s" }
            ),
            context: unclaimed_notice_context(&unclaimed, &crate::pane::herdr_session_label()),
            position: None,
            target: None,
            anchor_pane: None,
        });
        self.sync_toast_deadline(previous);
    }
}

impl App {
    /// A close or respawn whose herdr-core program core did not confirm
    /// ended (fork issue 347): no pane shows it now, so a notice says the
    /// program may run on and where to find it. The core backend logged it
    /// at warn.
    pub(crate) fn report_unended_core_program(
        &mut self,
        unended: Option<crate::pane::UnendedCoreProgram>,
    ) {
        let Some(program) = unended else {
            return;
        };
        let previous = self.state.toast.clone();
        self.state.post_notification(ToastNotification {
            kind: ToastKind::NeedsAttention,
            title: "A herdr-core program may still run with no pane".into(),
            context: format!(
                "Terminal {} in core session {}: {}. {ORPHANS_HINT}",
                program.address, program.session, program.why
            ),
            position: None,
            target: None,
            anchor_pane: None,
        });
        self.sync_toast_deadline(previous);
    }
}

/// Where a person adopts or ends a herdr-core program no pane shows (fork
/// issue 347).
pub(crate) const ORPHANS_HINT: &str = "Adopt or end one: herdr pane orphans";

impl App {
    /// Live core terminals labelled for this session that no pane shows, now
    /// (D10 "Orphans"): the startup check's, which looks only when this
    /// server uses core. Asks each known core session on the server loop.
    pub(crate) fn unclaimed_core_terminals(&self) -> Vec<crate::pane::UnclaimedCoreTerminal> {
        crate::pane::unclaimed_core_terminals(&self.core_terminal_claims())
    }

    /// The `(session, address)` of every core terminal a pane shows or
    /// waits for: none of them is an orphan.
    pub(crate) fn core_terminal_claims(&self) -> Vec<(String, String)> {
        // Claims are `(session, address)`: addresses are per core session
        // (core-phase3 D6). A pane waiting for its core claims its terminal
        // too, in case that core answers by now.
        let waiting = self
            .core_waiting_panes()
            .into_iter()
            .map(|(_, waiting)| waiting.link);
        self.terminal_runtimes
            .values()
            .filter_map(|runtime| runtime.core_terminal())
            .chain(waiting)
            .map(|link| (link.session, link.address))
            // A closed pane's terminal is being ended: it is no orphan.
            .chain(self.pane_closes.core_terminals())
            .collect()
    }
}

/// Whether a core address names a terminal on a core machine.
#[cfg(unix)]
pub(crate) fn on_machine(address: &str) -> bool {
    super::core_machine_panes::machine_of(address).is_some()
}

/// Without the core backend there are no machines.
#[cfg(not(unix))]
pub(crate) fn on_machine(_address: &str) -> bool {
    false
}

/// The orphan notice's look-up command, once per core session that holds
/// one (core-phase3 D5): the session to reach and the label that is ours.
fn unclaimed_notice_context(
    unclaimed: &[crate::pane::UnclaimedCoreTerminal],
    label: &str,
) -> String {
    let mut sessions: Vec<&str> = Vec::new();
    for terminal in unclaimed {
        if !sessions.contains(&terminal.session.as_str()) {
            sessions.push(&terminal.session);
        }
    }
    let commands: Vec<String> = sessions
        .iter()
        .map(|session| format!("HC_SESSION={session} hc ls --label herdr.session={label}"))
        .collect();
    format!(
        "Left running. See them: {}. {ORPHANS_HINT}",
        commands.join("; ")
    )
}

impl App {
    pub(crate) fn core_waiting_deadline(&self) -> Option<Instant> {
        self.core_waiting_retry_at
    }

    /// The next read of the core machines panes run on (core-phase5 D5).
    pub(crate) fn machine_poll_deadline(&self) -> Option<Instant> {
        #[cfg(unix)]
        {
            self.core_machine_poll_deadline()
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// The core machine `pane_id`'s program runs on, from its runtime or
    /// the link it holds without one. Such a pane is never started on this
    /// Mac: nothing here may respawn it (core-phase5 D5).
    pub(crate) fn pane_machine(&self, pane_id: PaneId) -> Option<String> {
        let (_, pane) = self.find_pane(pane_id)?;
        let terminal_id = &pane.attached_terminal_id;
        let link = self
            .terminal_runtimes
            .get(terminal_id)
            .and_then(crate::terminal::TerminalRuntime::core_terminal)
            .or_else(|| {
                self.state
                    .terminals
                    .get(terminal_id)
                    .and_then(crate::terminal::state::TerminalState::held_core_link)
            })?;
        link.machine()
    }

    /// Which herdr-core programs outlive this server's stop. A restart's
    /// next server attaches to all of them (core-backend D10); every other
    /// stop, a logout included, ends this Mac's and leaves those on a core
    /// machine running, which only a person's close of the pane ends; the
    /// saved link attaches them again (core-phase5 D5).
    ///
    /// Only a pane's program is kept: the next server finds only what the
    /// session saves, so a popup's program, which no save holds, would run
    /// on with no pane (fork issue 347). It ends as any other stop's does.
    pub(crate) fn keep_core_programs_for_stop(&self, restart: bool) {
        let in_panes: std::collections::HashSet<&crate::terminal::TerminalId> = self
            .state
            .workspaces
            .iter()
            .flat_map(|ws| ws.tabs.iter())
            .flat_map(|tab| tab.panes.values())
            .map(|pane| &pane.attached_terminal_id)
            .collect();
        for (terminal_id, runtime) in self.terminal_runtimes.iter() {
            if !in_panes.contains(terminal_id) {
                continue;
            }
            let on_machine = runtime
                .core_terminal()
                .is_some_and(|link| link.machine().is_some());
            if restart || on_machine {
                runtime.set_keep_core_terminal(true);
            }
        }
    }

    /// A create request with `on` just ran: arms the machine poll, which
    /// otherwise arms only at start and from its own answers, so a pane
    /// started on a machine at runtime is watched too (core-phase5 D5).
    pub(crate) fn after_machine_spawn(&mut self, on_machine: bool, response: String) -> String {
        #[cfg(unix)]
        if on_machine {
            self.schedule_core_machine_poll(Instant::now());
        }
        #[cfg(not(unix))]
        let _ = on_machine;
        response
    }

    /// Panes waiting for a core session itself: a pane on a core machine
    /// waits for its machine instead (`core_machine_panes`).
    fn core_session_waiting_panes(&self) -> Vec<(PaneId, crate::terminal::state::CoreWaiting)> {
        self.core_waiting_panes()
            .into_iter()
            .filter(|(_, waiting)| !on_machine(&waiting.link.address))
            .collect()
    }

    /// Panes waiting for Herdr Core, with what they wait for.
    fn core_waiting_panes(&self) -> Vec<(PaneId, crate::terminal::state::CoreWaiting)> {
        self.state
            .workspaces
            .iter()
            .flat_map(|ws| ws.tabs.iter())
            .flat_map(|tab| tab.layout.pane_ids())
            .filter_map(|pane_id| {
                let waiting = self.state.pane_terminal(pane_id)?.core_waiting()?;
                Some((pane_id, waiting.clone()))
            })
            .collect()
    }

    /// The public ids `pane_id` had before a move or an adoption (fork issue
    /// 347), which its core terminal may still be labelled for; sorted, so
    /// each try goes in the same order.
    #[cfg(unix)]
    fn former_public_pane_ids(&self, pane_id: PaneId) -> Vec<String> {
        let mut former: Vec<String> = self
            .state
            .public_pane_id_aliases
            .iter()
            .filter(|(_, alias)| **alias == pane_id)
            .map(|(id, _)| id.clone())
            .collect();
        former.sort();
        former
    }

    /// Arms the next look for the cores that waiting panes need.
    pub(crate) fn schedule_core_waiting_retry(&mut self, now: Instant) {
        if self.core_waiting_retry_at.is_none() && !self.core_session_waiting_panes().is_empty() {
            self.core_waiting_retry_at = Some(now + CORE_WAITING_RETRY);
        }
    }

    /// When it is time, asks on a thread of its own whether the cores that
    /// waiting panes need answer, so a hung core never holds the server
    /// loop; `CoreSessionsAnswered` brings the answer back. A primary core
    /// that stays down is started once from there (fork issue 639).
    #[cfg(unix)]
    pub(crate) fn retry_core_waiting_panes_if_due(&mut self, now: Instant) -> bool {
        if self.core_waiting_retry_at.is_none_or(|at| now < at) {
            return false;
        }
        self.core_waiting_retry_at = None;
        let mut sessions: Vec<String> = self
            .core_session_waiting_panes()
            .into_iter()
            .map(|(_, waiting)| waiting.link.session)
            .collect();
        sessions.sort_unstable();
        sessions.dedup();
        if sessions.is_empty() {
            return false;
        }
        let events = self.event_tx.clone();
        let probe = std::thread::Builder::new()
            .name("herdr-core-probe".into())
            .spawn(move || {
                let sessions = sessions
                    .into_iter()
                    .filter(|session| crate::pane::waited_core_session_answers(session))
                    .collect();
                let _ = events
                    .blocking_send(crate::events::AppEvent::CoreSessionsAnswered { sessions });
            });
        if let Err(err) = probe {
            warn!(err = %err, "could not start the herdr-core probe; retrying later");
            self.core_waiting_retry_at = Some(now + CORE_WAITING_RETRY);
        }
        false
    }

    #[cfg(not(unix))]
    pub(crate) fn retry_core_waiting_panes_if_due(&mut self, _now: Instant) -> bool {
        false
    }

    /// Panes waiting for a core in `sessions`, which just answered, attach
    /// to their terminal, or by D1b's table start fresh or keep waiting.
    #[cfg(unix)]
    pub(crate) fn attach_waiting_panes(&mut self, sessions: &[String], now: Instant) {
        let mut changed = false;
        for (pane_id, waiting) in self.core_session_waiting_panes() {
            if sessions.contains(&waiting.link.session) {
                changed |= self.attach_waiting_pane(pane_id, waiting);
            }
        }
        self.schedule_core_waiting_retry(now);
        if changed {
            self.state.mark_session_dirty();
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
    }

    /// One waiting pane's try. Returns whether the pane changed. The link
    /// stays held until the program attaches or is proven gone (security
    /// review M3, Sol H5).
    #[cfg(unix)]
    fn attach_waiting_pane(
        &mut self,
        pane_id: PaneId,
        waiting: crate::terminal::state::CoreWaiting,
    ) -> bool {
        use crate::persist::SearchOutcome;
        use crate::terminal::state::{CoreWaitReason, CoreWaiting, PaneHold};
        let outcome = match self.attach_core_terminal(pane_id, &waiting) {
            Ok(()) => return true,
            Err(failure) => {
                let program = crate::platform::ProgramLiveness::of_pane(
                    waiting.link.program,
                    waiting.link.agent,
                    self.program_start_token,
                );
                if crate::persist::after_failed_attach(failure, program)
                    == crate::persist::AfterFailedAttach::Wait
                {
                    return false;
                }
                crate::persist::search_after_failed_attach(
                    &waiting.link,
                    waiting.public_pane_id.as_deref(),
                )
            }
        };
        let Some(terminal) = self.state.pane_terminal_mut(pane_id) else {
            return false;
        };
        let directory_gone = waiting.why == CoreWaitReason::DirectoryUnavailable;
        match outcome {
            SearchOutcome::Fresh if directory_gone => {
                terminal.hold = None;
                terminal.restore_error = Some(
                    "Saved directory is unavailable. Restore the directory and restart this session."
                        .into(),
                );
                terminal.revision = terminal.revision.saturating_add(1);
            }
            SearchOutcome::Fresh => {
                terminal.hold = None;
                tracing::info!(
                    pane = pane_id.raw(),
                    session = %waiting.link.session,
                    "herdr-core answered and the pane's program is gone; starting it fresh"
                );
                self.resume_suspended_pane(pane_id);
            }
            SearchOutcome::Incomplete => return false,
            SearchOutcome::One(one) => {
                let moved = CoreWaiting {
                    link: one,
                    public_pane_id: waiting.public_pane_id.clone(),
                    why: if directory_gone {
                        CoreWaitReason::DirectoryUnavailable
                    } else {
                        CoreWaitReason::Unreachable
                    },
                };
                terminal.hold = Some(PaneHold::CoreWaiting(moved.clone()));
                terminal.revision = terminal.revision.saturating_add(1);
                if self.attach_core_terminal(pane_id, &moved).is_err() {
                    return true;
                }
            }
            SearchOutcome::Conflict(found) => {
                let why = CoreWaitReason::Conflict(found);
                if waiting.why == why {
                    return false;
                }
                terminal.hold = Some(PaneHold::CoreWaiting(CoreWaiting { why, ..waiting }));
                terminal.revision = terminal.revision.saturating_add(1);
            }
        }
        true
    }

    /// Attaches `pane_id` to the terminal `waiting` names and installs it.
    #[cfg(unix)]
    pub(super) fn attach_core_terminal(
        &mut self,
        pane_id: PaneId,
        waiting: &crate::terminal::state::CoreWaiting,
    ) -> Result<(), crate::pane::CoreAttachFailure> {
        let Some((ws_idx, pane)) = self.find_pane(pane_id) else {
            return Err(crate::pane::CoreAttachFailure::Unreachable);
        };
        let terminal_id = pane.attached_terminal_id.clone();
        let (rows, cols) = self
            .state
            .new_pane_size(crate::ui::NewPanePlacement::Existing {
                ws_idx,
                pane: pane_id,
            });
        let reattach = |public_pane_id: Option<String>| {
            crate::terminal::TerminalRuntime::reattach_core(
                pane_id,
                rows,
                cols,
                waiting.link.clone(),
                public_pane_id,
                self.state.pane_scrollback_limit_bytes,
                self.state.host_terminal_theme,
                self.pane_host_terminal_appearance(),
                self.event_tx.clone(),
                self.render_notify.clone(),
                self.render_dirty.clone(),
            )
            .map_err(|err| crate::pane::core_attach_failure(&err))
        };
        let mut attached = reattach(waiting.public_pane_id.clone());
        // Labelled for an id the pane had before a move or an adoption: still
        // the pane's own terminal, as the first restore tries it (fork issue
        // 347). Without this a retry once core answers would start the pane
        // fresh and leave its program running with no pane.
        let mut by_former_id = false;
        for former in self.former_public_pane_ids(pane_id) {
            if attached.as_ref().err() != Some(&crate::pane::CoreAttachFailure::NotOurs) {
                break;
            }
            attached = reattach(Some(former));
            by_former_id = attached.is_ok();
        }
        let runtime = attached?;
        if by_former_id {
            if let Some(current) = self
                .public_pane_id(ws_idx, pane_id)
                .or_else(|| waiting.public_pane_id.clone())
            {
                runtime.relabel_core_pane_id(&current);
            }
        }
        tracing::info!(
            pane = pane_id.raw(),
            session = %waiting.link.session,
            address = %waiting.link.address,
            "a pane waiting for herdr-core attached to its terminal"
        );
        self.terminal_runtimes.insert(terminal_id.clone(), runtime);
        if let Some(terminal) = self.state.terminals.get_mut(&terminal_id) {
            terminal.hold = None;
            terminal.revision = terminal.revision.saturating_add(1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::unclaimed_notice_context;
    use crate::pane::UnclaimedCoreTerminal;

    // V6 (core-phase3 D5): one look-up per session that holds an orphan,
    // each with that session and this herdr session's label.
    #[test]
    fn the_orphan_notice_names_each_session_with_our_label() {
        let orphan = |session: &str, address: &str| UnclaimedCoreTerminal {
            session: session.into(),
            address: address.into(),
            pane_id: None,
        };
        assert_eq!(
            unclaimed_notice_context(
                &[
                    orphan("herdr", "t8"),
                    orphan("herdr", "t9"),
                    orphan("default", "t7")
                ],
                "herdr"
            ),
            "Left running. See them: HC_SESSION=herdr hc ls --label herdr.session=herdr; \
             HC_SESSION=default hc ls --label herdr.session=herdr. \
             Adopt or end one: herdr pane orphans"
        );
    }
}

/// A server that comes up with saved core panes while its core is down (fork
/// issue 639): what the panes' retries do about it. The core is a fake.
#[cfg(all(test, unix))]
mod start_for_saved_panes_tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use super::*;
    use crate::events::AppEvent;
    use crate::pane::{core_start_hooks as hooks, FakeCore};
    use crate::terminal::state::{CoreWaitReason, CoreWaiting, PaneHold};

    static STARTS: AtomicUsize = AtomicUsize::new(0);
    static STARTED: Mutex<Option<FakeCore>> = Mutex::new(None);

    fn starts() -> usize {
        STARTS.load(Ordering::Acquire)
    }

    fn socket() -> PathBuf {
        std::env::temp_dir().join(format!("hcw-{}/p.sock", std::process::id()))
    }

    /// A core comes up at the primary's socket; it has the pane's terminal.
    fn core_comes_up() {
        let socket = socket();
        let _ = std::fs::remove_file(&socket);
        let dir = socket.parent().expect("dir").to_path_buf();
        *STARTED.lock().expect("lock") = Some(FakeCore::start_in(dir, "p.sock", |_| {}));
    }

    fn start_works(_session: &str) -> Result<(), hooks::CoreError> {
        STARTS.fetch_add(1, Ordering::AcqRel);
        core_comes_up();
        Ok(())
    }

    fn start_fails(_session: &str) -> Result<(), hooks::CoreError> {
        STARTS.fetch_add(1, Ordering::AcqRel);
        Err(hooks::failed_start())
    }

    /// An app with one saved pane that waits for the primary core, whose
    /// socket file is there and refuses, as after a restart of the computer.
    fn app_with_a_waiting_pane() -> (App, PaneId) {
        let socket = socket();
        let dir = socket.parent().expect("dir");
        std::fs::create_dir_all(dir).expect("dir");
        std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .expect("mode");
        drop(std::os::unix::net::UnixListener::bind(&socket).expect("bind"));
        std::env::set_var("HC_SOCKET", &socket);

        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("saved")];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        let pane = app.state.workspaces[0].tabs[0].root_pane;
        app.state.pane_terminal_mut(pane).expect("terminal").hold =
            Some(PaneHold::CoreWaiting(CoreWaiting {
                link: crate::pane::CoreTerminalLink {
                    agent: None,
                    session: crate::pane::core_session_name(),
                    address: "t7".into(),
                    program: None,
                    launch: None,
                    far_pid: None,
                    machine_cwd: None,
                },
                public_pane_id: Some("w1-p2".into()),
                why: CoreWaitReason::Unreachable,
            }));
        (app, pane)
    }

    /// The panes' retry `seconds` after the first, with everything it sent
    /// handled.
    async fn retry(app: &mut App, seconds: u64) {
        hooks::set_clock_ahead(Duration::from_secs(seconds));
        let now = Instant::now();
        app.core_waiting_retry_at = Some(now);
        app.retry_core_waiting_panes_if_due(now);
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), app.event_rx.recv())
                .await
                .expect("the probe answers")
                .expect("an event");
            let answered = matches!(event, AppEvent::CoreSessionsAnswered { .. });
            app.handle_internal_event(event);
            if answered {
                return;
            }
        }
    }

    fn waits(app: &App, pane: PaneId) -> bool {
        app.state
            .pane_terminal(pane)
            .is_some_and(|terminal| terminal.core_waiting().is_some())
    }

    fn notices(app: &App) -> Vec<String> {
        app.state
            .toast
            .iter()
            .map(|toast| format!("{}: {}", toast.title, toast.context))
            .collect()
    }

    fn clean_up() {
        *STARTED.lock().expect("lock") = None;
        let _ = std::fs::remove_dir_all(socket().parent().expect("dir"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_core_is_started_after_the_wait_and_the_pane_attaches() {
        let (mut app, pane) = app_with_a_waiting_pane();
        hooks::on_start(start_works);
        for seconds in [0, 10, 20, 29] {
            retry(&mut app, seconds).await;
            assert_eq!(starts(), 0, "{seconds} s");
            assert!(waits(&app, pane));
        }
        retry(&mut app, 31).await;
        assert_eq!(starts(), 1);
        assert!(!waits(&app, pane), "attached");
        assert_eq!(notices(&app), Vec::<String>::new());
        clean_up();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_start_is_not_tried_again_and_raises_one_notice() {
        let (mut app, pane) = app_with_a_waiting_pane();
        hooks::on_start(start_fails);
        retry(&mut app, 0).await;
        retry(&mut app, 31).await;
        assert_eq!(starts(), 1);
        let session = crate::pane::core_session_name();
        assert_eq!(
            notices(&app),
            [format!(
                "Herdr Core does not start: Run `HC_SESSION={session} hc server start`. Saved panes \
                 wait for Herdr Core (session {session}) and attach once it runs. Herdr could not \
                 start it: herdr-core unavailable: hc server start exited with exit status: 1"
            )]
        );
        app.state.toast = None;
        for seconds in [41, 120, 3_600] {
            retry(&mut app, seconds).await;
        }
        assert_eq!(starts(), 1, "once");
        assert_eq!(notices(&app), Vec::<String>::new(), "said once");
        assert!(waits(&app, pane), "still waits, and nothing started");

        // A person starts it: the pane attaches at the next look.
        core_comes_up();
        retry(&mut app, 3_610).await;
        assert!(!waits(&app, pane));
        clean_up();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_server_over_ssh_starts_no_core_and_says_where_to() {
        let (mut app, pane) = app_with_a_waiting_pane();
        hooks::on_start(start_works);
        hooks::set_over_ssh(true);
        for seconds in [0, 31, 41] {
            retry(&mut app, seconds).await;
        }
        assert_eq!(starts(), 0);
        assert!(waits(&app, pane));
        let notices = notices(&app);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("not over SSH"), "{notices:?}");
        clean_up();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_core_a_person_stopped_is_not_started_for_saved_panes() {
        let (mut app, pane) = app_with_a_waiting_pane();
        hooks::on_start(start_works);
        hooks::stopped_by_person();
        for seconds in [0, 31, 120] {
            retry(&mut app, seconds).await;
        }
        assert_eq!(starts(), 0);
        assert!(waits(&app, pane));
        assert_eq!(notices(&app), Vec::<String>::new());
        clean_up();
    }

    // A pane of another core session never starts one, nor the primary.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pane_of_another_session_starts_nothing() {
        let (mut app, pane) = app_with_a_waiting_pane();
        hooks::on_start(start_works);
        let dir = socket().parent().expect("dir").to_path_buf();
        std::env::set_var("XDG_RUNTIME_DIR", &dir);
        let terminal = app.state.pane_terminal_mut(pane).expect("terminal");
        let Some(PaneHold::CoreWaiting(waiting)) = terminal.hold.as_mut() else {
            panic!("the pane waits");
        };
        waiting.link.session = "herdrdev-old".into();
        for seconds in [0, 31, 120] {
            retry(&mut app, seconds).await;
        }
        assert_eq!(starts(), 0);
        assert!(waits(&app, pane));
        clean_up();
    }
}
