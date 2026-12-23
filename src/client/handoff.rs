//! Staying attached across a live handoff (fork issue 94).
//!
//! On a live handoff the server tells its clients to reconnect once the new
//! server is up. A local app client restores the terminal, waits for the new
//! server's socket, and attaches again at the terminal's current size; a
//! detach, a normal server stop and a direct terminal attach still exit.
//! A federated client's Local endpoint supervisor reconnects while the shell
//! keeps running. When Local comes back on another build (issue 261), or the
//! server that took over refuses it (a rollback to an older build), the client
//! comes through here to re-exec onto that build.

use super::*;
use std::sync::Mutex;

/// How an app client session ended.
pub(super) enum ClientExit {
    Done,
    /// The server handed off to a new one; reconnect to it.
    HandedOff,
    /// A reconnect attempt found the old server still answering, refusing, or
    /// the new one not ready; wait and try again.
    Retry,
}

/// Slack on top of the exporter's own waits: pausing each pane (up to 2 s
/// each), quiescing the task store, a rollback, and the importer's startup work
/// before it serves clients.
#[cfg(unix)]
const RECONNECT_MARGIN: Duration = Duration::from_secs(60);

/// How long a client waits for a server after a live handoff. The window runs
/// from the moment the client leaves its session, which is before the exporter
/// has paused anything, so it must outlast everything the exporter can wait on
/// before it either commits or rolls back (fork issue 447). A 30 s window
/// closed every client when a handoff rolled back on a 30 s timeout.
#[cfg(unix)]
const RECONNECT_TIMEOUT: Duration =
    crate::server::handoff::EXPORTER_WAIT_WORST_CASE.saturating_add(RECONNECT_MARGIN);
/// Live handoff is Unix-only; a client on another platform never starts a window.
#[cfg(not(unix))]
const RECONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Whether this process was started by a client re-exec onto the server's build
/// ([`reexec::REEXEC_ENV_VAR`] is set to the build it exec'd for). That client
/// left a session during a live handoff, so it starts in reconnect mode: the new
/// server may not be committed yet, or may still roll back (fork issue 446).
/// Builds from before this fix already set the variable on exec.
pub(super) fn started_by_reexec(marker: Option<&std::ffi::OsStr>) -> bool {
    marker.is_some()
}

/// Whether the client ended because the server handed off to a new build.
pub(super) fn is_live_handoff_shutdown(err: &ClientError) -> bool {
    matches!(
        err,
        ClientError::ServerShutdown { reason: Some(reason) }
            if reason == crate::protocol::LIVE_HANDOFF_SHUTDOWN_REASON
    )
}

/// Whether a federated client leaves its session for the reconnect loop, which
/// re-execs onto the server's build: Local handed off, and the server that took
/// over then refused this client as incompatible (a rollback to an older
/// build). Until a handoff, a Local that needs attention is a configuration
/// problem the endpoint supervisor reports, not a build to follow.
pub(super) fn federated_local_follows_handoff(
    endpoint_is_local: bool,
    status: super::endpoint::ClientEndpointStatus,
    local_handed_off: bool,
) -> bool {
    endpoint_is_local
        && local_handed_off
        && status == super::endpoint::ClientEndpointStatus::Attention
}

/// Whether a federated client leaves its session for the reconnect loop when
/// Local comes back after a live handoff on another build (fork issue 261).
/// The endpoint supervisor reconnects Local inside the session, so without this
/// the client kept drawing with its old build after every update and ac had to
/// detach and reattach to see client-side changes. `guard` is the server build
/// a previous re-exec was for ([`super::reexec::REEXEC_ENV_VAR`]); the same
/// build is not followed twice.
pub(super) fn federated_local_follows_build(
    endpoint_is_local: bool,
    local_handed_off: bool,
    client: &str,
    server: Option<&str>,
    guard: Option<&str>,
) -> bool {
    endpoint_is_local
        && local_handed_off
        && matches!(
            super::reexec::decide(client, server, guard),
            super::reexec::ReexecDecision::Reexec(_)
        )
}

/// The error that hands a federated session to the reconnect loop as if Local
/// had shut down for a live handoff, so it takes the same reconnect and re-exec
/// path as a local client.
pub(super) fn federated_handoff_exit() -> ClientError {
    ClientError::ServerShutdown {
        reason: Some(crate::protocol::LIVE_HANDOFF_SHUTDOWN_REASON.to_owned()),
    }
}

/// Whether a session that ended with `err` follows the server to its successor
/// instead of exiting: only a live handoff, and only for an app client. A
/// direct terminal attach has no session to follow; a detach and a normal
/// server stop end the client.
pub(super) fn follows_handoff(err: &ClientError, app_client: bool) -> bool {
    app_client && is_live_handoff_shutdown(err)
}

/// Runs `session` until it ends for good. After a handoff, `wait` blocks until
/// the new server answers and the session runs again; its argument says
/// whether it is a reconnect.
pub(super) fn run_following_handoffs(
    start_reconnecting: bool,
    mut session: impl FnMut(bool) -> io::Result<ClientExit>,
    mut wait: impl FnMut(&Reconnect),
) -> io::Result<()> {
    // A re-exec'd client begins mid-handoff: same retry policy, fresh window.
    let mut reconnect: Option<Reconnect> = start_reconnecting.then(Reconnect::resumed);
    loop {
        match session(reconnect.is_some())? {
            ClientExit::Done => return Ok(()),
            ClientExit::HandedOff => reconnect = Some(Reconnect::begin()),
            ClientExit::Retry => {}
        }
        if let Some(reconnect) = &reconnect {
            wait(reconnect);
        }
    }
}

/// The client error a failed attach carries: the handshake error keeps its
/// [`ClientError`] as the `io::Error` source.
fn attach_failure(err: &io::Error) -> Option<&ClientError> {
    err.get_ref()
        .and_then(|source| source.downcast_ref::<ClientError>())
}

/// Whether a failed attach is a live handoff in progress.
pub(super) fn is_live_handoff_attach_failure(err: &io::Error) -> bool {
    attach_failure(err).is_some_and(is_live_handoff_shutdown)
}

/// Whether a failed attach, while reconnecting, may succeed once the new server
/// is ready: the old server still refusing, or the new one closing the
/// connection before it answers. A rejected or malformed handshake will not.
pub(super) fn is_transient_attach_failure(err: &io::Error) -> bool {
    matches!(
        attach_failure(err),
        Some(
            ClientError::ServerShutdown { .. }
                | ClientError::ConnectionLost(_)
                | ClientError::ConnectionFailed(_)
        )
    )
}

/// One reconnect after a live handoff: a window in which refused or failed
/// connects are retried.
pub(super) struct Reconnect {
    deadline: std::time::Instant,
}

impl Reconnect {
    pub(super) fn begin() -> Self {
        eprintln!("herdr: live update in progress; reconnecting…");
        Self::begin_at(std::time::Instant::now())
    }

    /// The window of a client that was re-exec'd mid-handoff: it starts now,
    /// not when the previous process left its session.
    pub(super) fn resumed() -> Self {
        Self::begin_at(std::time::Instant::now())
    }

    fn begin_at(now: std::time::Instant) -> Self {
        Self {
            deadline: now + RECONNECT_TIMEOUT,
        }
    }

    fn remaining_at(&self, now: std::time::Instant) -> Duration {
        self.deadline.saturating_duration_since(now)
    }

    /// Block until the new server's socket accepts, then decide whether this
    /// client should re-exec onto the server's build (fork issue 165). Exits the
    /// process when the server does not come back in time.
    pub(super) fn wait_for_server(&self) {
        // The old server's socket can still answer, refusing, for a moment
        // after it hands off; give the new one room to bind.
        std::thread::sleep(Duration::from_millis(200));
        let remaining = self.remaining_at(std::time::Instant::now());
        // A reattach that keeps failing against a reachable socket ends here too.
        if remaining.is_zero()
            || !wait_for_socket(&client_socket_path(), remaining, quit_signalled())
        {
            eprintln!(
                "herdr: the updated server did not come back; run `{}` to reattach",
                crate::session::local_attach_command()
            );
            std::process::exit(1);
        }
        // A remote viewer runs this machine's binary against another
        // machine's server: it follows the install here (fork issue 486).
        if super::handshake::is_remote_client_process() {
            reexec::reexec_onto_installed_build();
        } else {
            reexec::reexec_onto_server_build();
        }
    }
}

/// Wait until the client socket accepts a connection, up to `timeout`, or
/// until `quit` is raised. True when a server is there.
fn wait_for_socket(path: &std::path::Path, timeout: Duration, quit: &AtomicBool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if quit.load(Ordering::Acquire) {
            return false;
        }
        if crate::ipc::connect_local_stream(path).is_ok() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Raised by SIGINT, SIGTERM and SIGHUP, and never lowered.
static QUIT_SIGNALLED: AtomicBool = AtomicBool::new(false);
/// The running session's quit flag, which the signal handler raises as well.
static SESSION_QUIT: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

pub(super) fn quit_signalled() -> &'static AtomicBool {
    &QUIT_SIGNALLED
}

/// The quit flag of a new session. The termination handler can be installed
/// only once per process, and a client that reconnects after a handoff runs
/// several sessions, so the handler raises whichever session is current. A
/// session raises its own flag when it ends, which stops the reader threads it
/// started (a stale stdin reader would take the next session's input).
pub(super) fn new_session_quit_flag() -> Arc<AtomicBool> {
    static HANDLER: std::sync::Once = std::sync::Once::new();
    HANDLER.call_once(|| {
        // ctrlc's "termination" feature also catches SIGTERM/SIGHUP so direct
        // termination signals still run the quit path and TerminalGuard::Drop.
        if let Err(err) = ctrlc::set_handler(|| {
            QUIT_SIGNALLED.store(true, Ordering::Release);
            if let Ok(current) = SESSION_QUIT.lock() {
                if let Some(flag) = current.as_ref() {
                    flag.store(true, Ordering::Release);
                }
            }
        }) {
            warn!(%err, "failed to install termination handler; terminal restore relies on TerminalGuard::Drop and the panic hook");
        }
    });
    let flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut current) = SESSION_QUIT.lock() {
        *current = Some(flag.clone());
    }
    // A signal that arrived before this session registered still applies.
    if QUIT_SIGNALLED.load(Ordering::Acquire) {
        flag.store(true, Ordering::Release);
    }
    flag
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_live_handoff_shutdown_reason_counts_as_a_handoff() {
        let handoff = ClientError::ServerShutdown {
            reason: Some(crate::protocol::LIVE_HANDOFF_SHUTDOWN_REASON.to_owned()),
        };
        let detached = ClientError::ServerShutdown {
            reason: Some("detached".to_owned()),
        };
        let stopped = ClientError::ServerShutdown { reason: None };
        let lost = ClientError::ConnectionLost(io::Error::other("gone"));
        assert!(is_live_handoff_shutdown(&handoff));
        assert!(!is_live_handoff_shutdown(&detached));
        assert!(!is_live_handoff_shutdown(&stopped));
        assert!(!is_live_handoff_shutdown(&lost));
    }

    #[test]
    fn a_federated_client_follows_local_back_from_a_handoff_on_another_build() {
        // Fork issue 261: Local reconnected inside the session on the new build,
        // and the client kept drawing with its old one.
        const OLD: &str = "0.9.5-ac-beta.179-kostic";
        const NEW: &str = "0.9.5-ac-beta.181-fagioli";
        assert!(federated_local_follows_build(
            true,
            true,
            OLD,
            Some(NEW),
            None
        ));
        // Which builds count as a differing server is `reexec::decide`'s table;
        // the loop guard must still reach it: one for this server build
        // stays, one for an earlier build does not block a later handoff.
        assert!(!federated_local_follows_build(
            true,
            true,
            OLD,
            Some(NEW),
            Some(NEW)
        ));
        assert!(federated_local_follows_build(
            true,
            true,
            OLD,
            Some(NEW),
            Some("0.9.5-ac-beta.180-milik")
        ));
        // Only Local, and only after a live handoff: a reconnect after a network
        // drop or a saved machine's server never moves this client.
        assert!(!federated_local_follows_build(
            true,
            false,
            OLD,
            Some(NEW),
            None
        ));
        assert!(!federated_local_follows_build(
            false,
            true,
            OLD,
            Some(NEW),
            None
        ));
    }

    #[test]
    fn a_handshake_refused_by_a_handing_off_server_is_a_handoff_not_an_error() {
        let handoff = io::Error::other(ClientError::ServerShutdown {
            reason: Some(crate::protocol::LIVE_HANDOFF_SHUTDOWN_REASON.to_owned()),
        });
        let stopped = io::Error::other(ClientError::ServerShutdown { reason: None });
        assert!(is_live_handoff_attach_failure(&handoff));
        assert!(!is_live_handoff_attach_failure(&stopped));
        assert!(!is_live_handoff_attach_failure(&io::Error::other("plain")));
        // While reconnecting, a refusal or a dropped connection is retried; a
        // rejected handshake is not.
        assert!(is_transient_attach_failure(&handoff));
        assert!(is_transient_attach_failure(&stopped));
        assert!(is_transient_attach_failure(&io::Error::other(
            ClientError::ConnectionLost(io::Error::other("eof"))
        )));
        assert!(!is_transient_attach_failure(&io::Error::other(
            ClientError::HandshakeRejected {
                version: 1,
                error: "no".into()
            }
        )));
        assert!(!is_transient_attach_failure(&io::Error::other("plain")));
        // The text a user sees is unchanged by keeping the typed source.
        assert_eq!(
            handoff.to_string(),
            "server shut down: live update in progress; reconnect after handoff completes"
        );
    }

    #[test]
    fn a_normal_stop_a_detach_and_a_direct_attach_do_not_follow_a_handoff() {
        let handoff = ClientError::ServerShutdown {
            reason: Some(crate::protocol::LIVE_HANDOFF_SHUTDOWN_REASON.to_owned()),
        };
        let detached = ClientError::ServerShutdown {
            reason: Some("detached".to_owned()),
        };
        let stopped = ClientError::ServerShutdown { reason: None };
        assert!(follows_handoff(&handoff, true));
        assert!(!follows_handoff(&handoff, false));
        assert!(!follows_handoff(&detached, true));
        assert!(!follows_handoff(&stopped, true));
    }

    #[test]
    fn a_session_that_ends_normally_does_not_wait_or_rerun() {
        let mut runs = Vec::new();
        let mut waits = 0;
        run_following_handoffs(
            false,
            |reconnecting| {
                runs.push(reconnecting);
                Ok(ClientExit::Done)
            },
            |_| waits += 1,
        )
        .expect("done");
        assert_eq!(runs, [false]);
        assert_eq!(waits, 0);
    }

    #[test]
    fn a_handoff_waits_then_reattaches_and_retries_until_the_session_runs() {
        let mut exits = vec![ClientExit::Done, ClientExit::Retry, ClientExit::HandedOff];
        let mut runs = Vec::new();
        let mut waits = 0;
        run_following_handoffs(
            false,
            |reconnecting| {
                runs.push(reconnecting);
                Ok(exits.pop().expect("an exit per run"))
            },
            |_| waits += 1,
        )
        .expect("done");
        // First run ends in a handoff, the reconnect is retried once, then runs.
        assert_eq!(runs, [false, true, true]);
        assert_eq!(waits, 2);
    }

    #[test]
    fn a_reexecd_client_starts_in_reconnect_mode_and_retries_a_failed_attach() {
        // Fork issue 446: the exec'd client attaches while the importer has not
        // committed; a rollback or a slow commit must be retried, not fatal.
        let mut exits = vec![ClientExit::Done, ClientExit::Retry];
        let mut runs = Vec::new();
        let mut waits = 0;
        run_following_handoffs(
            true,
            |reconnecting| {
                runs.push(reconnecting);
                Ok(exits.pop().expect("an exit per run"))
            },
            |_| waits += 1,
        )
        .expect("done");
        assert_eq!(runs, [true, true]);
        assert_eq!(waits, 1);
    }

    #[test]
    fn only_a_client_started_by_a_reexec_starts_in_reconnect_mode() {
        assert!(!started_by_reexec(None));
        assert!(started_by_reexec(Some(std::ffi::OsStr::new(
            "0.16.1-ac-beta.1"
        ))));
    }

    #[cfg(unix)]
    #[test]
    fn the_reconnect_window_outlasts_the_exporters_rollback_timeouts() {
        // Fork issue 447: the window opens when the client leaves its session,
        // before the exporter pauses anything; the old 30 s closed every client
        // when the handoff rolled back on a 30 s timeout.
        let start = std::time::Instant::now();
        let reconnect = Reconnect::begin_at(start);
        let rollback_done = crate::server::handoff::EXPORTER_WAIT_WORST_CASE;
        // The probe (3 s), five 30 s waits (connection, token, validation,
        // restored, ready) and the owned ack (0.5 s), one after another.
        assert!(rollback_done >= Duration::from_millis(153_500));
        assert!(
            reconnect.remaining_at(start + rollback_done) >= RECONNECT_MARGIN,
            "the window must still be open, with the margin to spare, when the exporter gives up"
        );
        assert!(reconnect.remaining_at(start + RECONNECT_TIMEOUT).is_zero());
    }

    #[test]
    fn a_session_error_ends_the_client_without_waiting() {
        let mut waits = 0;
        let err =
            run_following_handoffs(false, |_| Err(io::Error::other("rejected")), |_| waits += 1)
                .expect_err("error");
        assert_eq!(err.to_string(), "rejected");
        assert_eq!(waits, 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_handshake_with_a_handing_off_server_reports_the_handoff() {
        use crate::ipc::{bind_local_listener, connect_local_stream};
        use interprocess::local_socket::traits::Listener as _;
        let dir = std::env::temp_dir().join(format!("hhs-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("client.sock");
        let _ = std::fs::remove_file(&path);
        let listener = bind_local_listener(&path).expect("bind");
        // The server keeps its end open until the client is done: macOS refuses
        // socket options on a connection whose peer has already closed.
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut stream = listener.accept().expect("accept");
            let _hello: ClientMessage =
                protocol::read_message(&mut stream, protocol::MAX_FRAME_SIZE).expect("hello");
            protocol::write_message(
                &mut stream,
                &ServerMessage::ServerShutdown {
                    reason: Some(crate::protocol::LIVE_HANDOFF_SHUTDOWN_REASON.to_owned()),
                },
            )
            .expect("shutdown");
            let _ = done_rx.recv();
        });
        let mut stream = connect_local_stream(&path).expect("connect");
        // The client shell's endpoint hello, as an app client sends it.
        let err = do_handshake(
            &mut stream,
            80,
            24,
            0,
            0,
            crate::client::handshake::HandshakePixelCapabilities {
                exact_geometry: false,
                sgr_mouse: false,
            },
            Some(crate::protocol::ClientSurfaceSize { cols: 80, rows: 24 }),
            false,
            false,
            true,
            true,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .map(|_| ())
        .expect_err("a handing-off server refuses");
        let _ = done_tx.send(());
        server.join().expect("server thread");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(is_live_handoff_shutdown(&err), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn waiting_for_the_server_ends_when_its_socket_accepts() {
        let dir = std::env::temp_dir().join(format!("hcw-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("client.sock");
        let _ = std::fs::remove_file(&path);
        let bind_path = path.clone();
        let binder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            std::os::unix::net::UnixListener::bind(&bind_path).expect("bind")
        });
        let quit = AtomicBool::new(false);

        assert!(wait_for_socket(&path, Duration::from_secs(5), &quit));
        drop(binder.join());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn waiting_for_the_server_gives_up_on_timeout_or_quit() {
        let path = std::env::temp_dir().join(format!("hcw-none-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let quit = AtomicBool::new(false);
        assert!(!wait_for_socket(&path, Duration::from_millis(200), &quit));

        quit.store(true, Ordering::Release);
        assert!(!wait_for_socket(&path, Duration::from_secs(30), &quit));
    }

    #[test]
    fn a_federated_client_follows_the_server_build_only_when_local_refuses_it_after_a_handoff() {
        use super::super::endpoint::ClientEndpointStatus::{
            Attention, Connecting, Disabled, Online, Reconnecting,
        };
        // Local handed off and the server that took over refused this client:
        // follow its build, as a local client does.
        assert!(federated_local_follows_handoff(true, Attention, true));
        // Still coming back, or back: the supervisor keeps reconnecting.
        for status in [Connecting, Reconnecting, Online, Disabled] {
            assert!(
                !federated_local_follows_handoff(true, status, true),
                "{status:?}"
            );
        }
        // No handoff: a Local that needs attention is shown, not followed.
        assert!(!federated_local_follows_handoff(true, Attention, false));
        // A saved machine needing attention never restarts the client.
        assert!(!federated_local_follows_handoff(false, Attention, true));

        // The exit takes the local client's reconnect and re-exec path.
        assert!(follows_handoff(&federated_handoff_exit(), true));
        assert!(is_live_handoff_shutdown(&federated_handoff_exit()));
    }
}
