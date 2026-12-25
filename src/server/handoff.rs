#[cfg(unix)]
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, RawFd};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use tracing::{info, warn};

#[cfg(unix)]
const HANDOFF_VERSION: u32 = 1;
#[cfg(unix)]
const READY_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(unix)]
const OWNED_ACK_TIMEOUT: Duration = Duration::from_millis(500);
// Descriptors are transferred in batches of this size. A single SCM_RIGHTS
// control message caps out at 253 descriptors on Linux and 254 on macOS, so the
// batch stays well below both limits and the number of panes stays unbounded.
#[cfg(unix)]
const FDS_PER_MESSAGE: usize = 64;
// An importer that announces this capability receives descriptors in batches.
// One that announces nothing is either a batching build from before the
// capability (v0.9.1 up to this change) or a build from before batching, which
// reads them all with a single recvmsg; its version tells them apart.
#[cfg(unix)]
const FD_BATCHES_CAPABILITY: &str = "fd-batches";
// An importer that announces this capability takes the old server's session
// lock descriptor after the pane descriptors (fork issue 319). It announces it
// only when the manifest offers the lock, and an older exporter offers none.
#[cfg(unix)]
const SERVER_LOCK_CAPABILITY: &str = "server-lock";
// The first release whose importer reads descriptors in batches (d66c39d5).
#[cfg(unix)]
const FIRST_BATCHING_VERSION: (u64, u64, u64) = (0, 9, 1);
#[cfg(unix)]
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
// The most descriptors one SCM_RIGHTS message carries on every supported
// platform (Linux's SCM_MAX_FD), so the most panes a pre-batching importer can
// take.
#[cfg(unix)]
const SINGLE_MESSAGE_FD_LIMIT: usize = 253;
#[cfg(unix)]
pub(crate) const MAX_REPLAY_BYTES_PER_PANE: usize = 8 * 1024;
#[cfg(unix)]
pub(crate) const COMMIT_TIMEOUT: Duration = READY_TIMEOUT;
/// The waits on the importer the exporter makes one after another, each
/// bounded by [`READY_TIMEOUT`]: its connection, its token, its validation
/// (`accept_and_validate_as`), `restored` and `ready`. `committed` is sent,
/// not waited for.
#[cfg(unix)]
const EXPORTER_READY_WAITS: u64 = 5;
/// The longest the exporter waits on the importer before it rolls back: the
/// version probe, the [`EXPORTER_READY_WAITS`] and the owned ack. A client
/// reconnect window has to outlast it (fork issue 447).
#[cfg(unix)]
pub(crate) const EXPORTER_WAIT_WORST_CASE: Duration = Duration::from_millis(
    VERSION_PROBE_TIMEOUT.as_millis() as u64
        + EXPORTER_READY_WAITS * READY_TIMEOUT.as_millis() as u64
        + OWNED_ACK_TIMEOUT.as_millis() as u64,
);
/// Carries the import token to the replacement server; the environment,
/// unlike the arguments, is not visible to other users (security review H5).
const IMPORT_TOKEN_ENV: &str = "HERDR_HANDOFF_TOKEN";

/// Asks `--version` to list, on a line of its own, the handoff features of
/// this build; a build from before the variable ignores it.
pub(crate) const HANDOFF_FEATURES_ENV: &str = "HERDR_HANDOFF_FEATURES";
/// This build takes the import token from [`IMPORT_TOKEN_ENV`].
pub(crate) const HANDOFF_FEATURES: &str = "handoff-features: token-env";

/// The import token of `herdr server --handoff-import <socket>`, taken out of
/// the environment so panes never inherit it. An exporter that passes it as the
/// next argument (an older build, or a newer one handing off to an older
/// target) wins over the environment, which may hold a stale token an older
/// server kept for life.
pub(crate) fn take_import_token(args: &[String]) -> Option<String> {
    let from_env = std::env::var(IMPORT_TOKEN_ENV).ok();
    std::env::remove_var(IMPORT_TOKEN_ENV);
    args.get(4).cloned().or(from_env)
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
pub(crate) struct HandoffManifest {
    pub version: u32,
    pub source_version: String,
    pub source_protocol: u32,
    pub expected_version: Option<String>,
    pub expected_protocol: Option<u32>,
    pub snapshot: crate::persist::SessionSnapshot,
    pub panes: Vec<crate::handoff_runtime::HandoffRuntimeState>,
    /// An outer window title set over the API outlives the server that took the
    /// call, so a handoff carries it rather than falling back to the config.
    /// Absent from manifests written before this field existed.
    #[serde(default)]
    pub api_window_title: Option<String>,
    /// The exporting server's effective size, (cols, rows): its attached
    /// client's, or the size it had itself carried over a handoff. The
    /// importing server keeps panes at this size until a client attaches,
    /// instead of shrinking them to the headless default. Absent from
    /// manifests written before this field existed.
    #[serde(default)]
    pub client_size: Option<(u16, u16)>,
    /// Asks the importer to list its transport capabilities when it validates
    /// the manifest. An importer that predates the field ignores it and
    /// answers a bare `validated`, which tells the exporter it is that old.
    #[serde(default)]
    pub announce_capabilities: bool,
    /// A host restart or shutdown announced to the old server but not yet
    /// committed. Absent from manifests written before this field existed.
    #[serde(default)]
    pub host_shutdown_intent: Option<crate::platform::HostShutdownIntent>,
    /// The exporter holds the session's server lock and passes it to an
    /// importer that announces [`SERVER_LOCK_CAPABILITY`], so the lock is
    /// never free while the handoff runs (fork issue 319). Absent from
    /// manifests written before this field existed.
    #[serde(default)]
    pub server_lock: bool,
}

/// How the exporter sends descriptors to the importer it validated with.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FdTransport {
    /// Batches of [`FDS_PER_MESSAGE`], so any number of panes moves.
    Batches,
    /// One message holding every descriptor, for an importer from before
    /// batching.
    SingleMessage,
}

/// What the build a handoff starts can take, judged by its `--version`.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ImportTarget {
    /// It receives descriptors in batches. A version that can't be read
    /// counts as batching: every build since v0.9.1 is, and up to one batch
    /// reaches an older importer intact either way.
    pub(crate) batches: bool,
    /// It takes the import token from [`IMPORT_TOKEN_ENV`]. A build that
    /// does not say so also gets it as an argument, as before.
    pub(crate) token_in_env: bool,
}

/// The build at `import_exe`; `None` is this build.
#[cfg(unix)]
pub(crate) fn probe_import_target(import_exe: Option<&Path>) -> ImportTarget {
    let Some(exe) = import_exe else {
        return ImportTarget {
            batches: true,
            token_in_env: true,
        };
    };
    let output = probe_version(exe);
    ImportTarget {
        batches: version_receives_batches(output.as_deref()),
        token_in_env: output
            .as_deref()
            .is_some_and(|output| output.lines().any(|line| line == HANDOFF_FEATURES)),
    }
}

#[cfg(unix)]
fn version_receives_batches(version_output: Option<&str>) -> bool {
    version_output
        .and_then(crate::integration::version::extract_version_triple)
        .is_none_or(|version| version >= FIRST_BATCHING_VERSION)
}

/// `exe --version`, or `None` when it fails or takes longer than
/// [`VERSION_PROBE_TIMEOUT`].
#[cfg(unix)]
fn probe_version(exe: &Path) -> Option<String> {
    let mut child = Command::new(exe)
        .arg("--version")
        .env(HANDOFF_FEATURES_ENV, "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + VERSION_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                warn!(exe = %exe.display(), "could not read the handoff target's version");
                return None;
            }
        }
    }
    let mut output = String::new();
    child.stdout.take()?.read_to_string(&mut output).ok()?;
    Some(output)
}

/// Refuses a handoff of more panes than one message carries to an importer
/// that needs them in one message.
#[cfg(unix)]
pub(crate) fn check_single_message_fits(panes: usize) -> io::Result<()> {
    if panes > SINGLE_MESSAGE_FD_LIMIT {
        let excess = panes - SINGLE_MESSAGE_FD_LIMIT;
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "the target build can't receive more than {SINGLE_MESSAGE_FD_LIMIT} panes in a live handoff and this session has {panes}; close {excess} pane{} or hand off to a newer build",
                if excess == 1 { "" } else { "s" }
            ),
        ));
    }
    Ok(())
}

/// The transport an importer's validation line allows for `panes` panes;
/// `importer_batches` is what its version says (see
/// [`probe_import_target`]). A pre-batching importer that could not take
/// them all in one message is refused here, before any descriptor moves, so
/// the exporter rolls back with every pane intact.
#[cfg(unix)]
fn fd_transport_for(
    validated: &str,
    panes: usize,
    importer_batches: bool,
) -> io::Result<FdTransport> {
    let mut words = validated.split_whitespace();
    if words.next() != Some("validated") {
        return Err(io::Error::other("handoff import did not validate manifest"));
    }
    if importer_batches || words.any(|capability| capability == FD_BATCHES_CAPABILITY) {
        return Ok(FdTransport::Batches);
    }
    check_single_message_fits(panes)?;
    Ok(FdTransport::SingleMessage)
}

/// What the importer answers once the manifest checks out.
#[cfg(unix)]
fn validated_line(manifest: &HandoffManifest) -> String {
    if importer_takes_server_lock(manifest) {
        format!("validated {FD_BATCHES_CAPABILITY} {SERVER_LOCK_CAPABILITY}\n")
    } else if manifest.announce_capabilities {
        format!("validated {FD_BATCHES_CAPABILITY}\n")
    } else {
        "validated\n".to_owned()
    }
}

/// Whether this importer takes the lock `manifest` offers.
#[cfg(unix)]
fn importer_takes_server_lock(manifest: &HandoffManifest) -> bool {
    manifest.announce_capabilities && manifest.server_lock
}

/// How the exporter goes on with the importer it validated with.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Validated {
    pub(crate) transport: FdTransport,
    /// The importer takes the session lock descriptor after the panes'.
    pub(crate) takes_server_lock: bool,
}

#[cfg(unix)]
pub(crate) struct ReceivedHandoff {
    pub manifest: HandoffManifest,
    pub fds: Vec<RawFd>,
    pub stream: UnixStream,
    /// The old server's session lock, the same open file it holds.
    pub server_lock: Option<std::os::fd::OwnedFd>,
}

#[cfg(unix)]
pub(crate) fn handoff_socket_path() -> PathBuf {
    crate::session::data_dir().join(format!("herdr-handoff-{}.sock", std::process::id()))
}

/// The replacement server a handoff started, as far as rollback may touch it.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportServer {
    /// Our own child, which rollback kills and reaps.
    Child(u32),
    /// Started through launchd, so not our child: the handoff socket's peer,
    /// known once it has connected and shown the token.
    Detached(Option<HandoffPeer>),
}

/// The process on the other end of the handoff socket, as it was when it
/// showed the token. Its identity tells it apart from a later process that
/// reuses the pid (security review H1).
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HandoffPeer {
    pid: u32,
    identity: Option<crate::platform::ProcessIdentity>,
}

#[cfg(unix)]
impl HandoffPeer {
    pub(crate) fn of(stream: &UnixStream) -> Option<Self> {
        let pid = crate::platform::unix_stream_peer_pid(stream)?;
        Some(Self {
            pid,
            identity: crate::platform::ProcessIdentity::of(pid),
        })
    }
}

#[cfg(unix)]
impl ImportServer {
    /// `pid` as `platform::spawn_handoff_server` returns it, 0 for launchd.
    fn from_spawn(pid: u32) -> Self {
        if pid == 0 {
            Self::Detached(None)
        } else {
            Self::Child(pid)
        }
    }

    /// Records the peer of the handoff connection that presented the token.
    pub(crate) fn with_peer(self, peer: Option<HandoffPeer>) -> Self {
        match self {
            Self::Child(pid) => Self::Child(pid),
            Self::Detached(known) => Self::Detached(known.or(peer)),
        }
    }

    pub(crate) fn pid(self) -> Option<u32> {
        match self {
            Self::Child(pid) => Some(pid),
            Self::Detached(peer) => peer.map(|peer| peer.pid),
        }
    }
}

/// What rollback does to the replacement server.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rollback {
    KillAndReap(u32),
    Kill(u32),
    /// The replacement cannot be identified, so nothing is signalled.
    Leave(Option<u32>),
}

/// A detached replacement is signalled only while its pid is still the
/// process that showed the token, leading its own session as the server does
/// once it has left its launchd job, and is not us. Without a recorded
/// identity nothing is signalled.
#[cfg(unix)]
fn rollback_for(
    server: ImportServer,
    own_pid: u32,
    identity_of: impl Fn(u32) -> Option<crate::platform::ProcessIdentity>,
) -> Rollback {
    match server {
        ImportServer::Child(pid) => Rollback::KillAndReap(pid),
        ImportServer::Detached(Some(HandoffPeer {
            pid,
            identity: Some(identity),
        })) if pid != own_pid && identity.session == pid && identity_of(pid) == Some(identity) => {
            Rollback::Kill(pid)
        }
        ImportServer::Detached(peer) => Rollback::Leave(peer.map(|peer| peer.pid)),
    }
}

#[cfg(unix)]
pub(crate) fn spawn_handoff_import(
    import_exe: Option<&Path>,
    target: ImportTarget,
    socket_path: &Path,
    token: &str,
) -> io::Result<ImportServer> {
    let fallback_exe;
    let exe = if let Some(import_exe) = import_exe {
        import_exe
    } else {
        fallback_exe = std::env::current_exe().map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("failed to determine herdr executable path: {err}"),
            )
        })?;
        &fallback_exe
    };
    let mut command = handoff_import_command(exe, socket_path, token, target.token_in_env);
    crate::platform::spawn_handoff_server(&mut command, user_context_request_pending(socket_path))
        .map(ImportServer::from_spawn)
        .map_err(|err| {
            io::Error::new(
                err.kind(),
                format!(
                    "failed to spawn handoff import server at {}: {err}",
                    exe.display()
                ),
            )
        })
}

#[cfg(unix)]
fn handoff_import_command(
    exe: &Path,
    socket_path: &Path,
    token: &str,
    token_in_env: bool,
) -> Command {
    let mut command = Command::new(exe);
    command
        .arg("server")
        .arg("--handoff-import")
        .arg(socket_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if token_in_env {
        command.env(IMPORT_TOKEN_ENV, token);
    } else {
        // An older build reads it only here and never removes the variable,
        // so it must not get one: its panes and later handoffs would carry it
        // (security review H5).
        command.env_remove(IMPORT_TOKEN_ENV).arg(token);
    }
    if crate::session::explicit_session_requested() {
        // The import child no longer has the original `--session` argument, so
        // stale socket overrides must not mask the inherited HERDR_SESSION.
        command
            .env_remove(crate::api::SOCKET_PATH_ENV_VAR)
            .env_remove(crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR);
    }
    command
}

#[cfg(unix)]
pub(crate) fn cleanup_failed_import_server(server: ImportServer) {
    match rollback_for(
        server,
        std::process::id(),
        crate::platform::ProcessIdentity::of,
    ) {
        Rollback::KillAndReap(pid) => kill_and_reap_import_child(pid),
        Rollback::Kill(pid) => {
            // SAFETY: plain syscall; the pid is still the handoff peer that
            // showed the token, matched by its session and start time.
            if unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) } == 0 {
                info!(pid, "killed handoff import server during rollback");
            } else {
                let err = io::Error::last_os_error();
                warn!(pid, err = %err, "failed to kill handoff import server during rollback");
            }
        }
        Rollback::Leave(pid) => {
            warn!(
                ?pid,
                "handoff import server started through launchd is no longer the process that connected, or cannot be identified; not signalling it during rollback"
            );
        }
    }
}

#[cfg(unix)]
fn kill_and_reap_import_child(pid: u32) {
    use std::os::unix::process::ExitStatusExt;

    let raw_pid = pid as libc::pid_t;
    let mut status = 0;
    // SAFETY: waitpid on our own child with a valid status pointer.
    match unsafe { libc::waitpid(raw_pid, &mut status, libc::WNOHANG) } {
        reaped if reaped == raw_pid => {
            let status = std::process::ExitStatus::from_raw(status);
            info!(pid, status = %status, "handoff import server exited during rollback");
            return;
        }
        0 => {}
        _ => {
            let err = io::Error::last_os_error();
            warn!(pid, err = %err, "failed to inspect handoff import server before rollback");
        }
    }

    // SAFETY: plain syscall on our own child's pid, which is not reaped yet.
    if unsafe { libc::kill(raw_pid, libc::SIGKILL) } != 0 {
        let err = io::Error::last_os_error();
        warn!(pid, err = %err, "failed to kill handoff import server during rollback");
    }
    // SAFETY: as above.
    if unsafe { libc::waitpid(raw_pid, &mut status, 0) } == raw_pid {
        let status = std::process::ExitStatus::from_raw(status);
        info!(pid, status = %status, "handoff import server reaped during rollback");
    } else {
        let err = io::Error::last_os_error();
        warn!(pid, err = %err, "failed to reap handoff import server during rollback");
    }
}

#[cfg(unix)]
pub(crate) fn bind_listener(socket_path: &Path) -> io::Result<UnixListener> {
    let _ = std::fs::remove_file(socket_path);
    let listener = crate::platform::bind_owner_only(socket_path)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

#[cfg(unix)]
pub(crate) fn accept_and_validate_on(
    listener: UnixListener,
    socket_path: &Path,
    token: &str,
    manifest: &HandoffManifest,
    importer_batches: bool,
) -> io::Result<(UnixStream, Validated)> {
    // SAFETY: getuid has no preconditions.
    let our_uid = unsafe { libc::getuid() };
    accept_and_validate_as(
        listener,
        socket_path,
        token,
        manifest,
        importer_batches,
        our_uid,
    )
}

/// Takes the one importer connection, which must come from `our_uid` and show
/// the token. Both checks stand on their own: the token does not stand in for
/// the owner check.
#[cfg(unix)]
fn accept_and_validate_as(
    listener: UnixListener,
    socket_path: &Path,
    token: &str,
    manifest: &HandoffManifest,
    importer_batches: bool,
    our_uid: u32,
) -> io::Result<(UnixStream, Validated)> {
    let (mut stream, _) = accept_with_timeout(&listener, READY_TIMEOUT)?;
    if !crate::platform::unix_stream_peer_is(&stream, our_uid) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "handoff import connection belongs to another user",
        ));
    }
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    stream.set_write_timeout(Some(READY_TIMEOUT))?;
    let token_line = read_line_unbuffered(&mut stream)?;
    if token_line.trim_end() != token {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "handoff import token mismatch",
        ));
    }

    serde_json::to_writer(&mut stream, manifest).map_err(io::Error::other)?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    let validated = read_line_unbuffered(&mut stream)?;
    let transport = fd_transport_for(&validated, manifest.panes.len(), importer_batches)?;
    let takes_server_lock = manifest.server_lock
        && validated
            .split_whitespace()
            .any(|capability| capability == SERVER_LOCK_CAPABILITY);
    let _ = std::fs::remove_file(socket_path);
    Ok((
        stream,
        Validated {
            transport,
            takes_server_lock,
        },
    ))
}

/// Sends the pane descriptors, then `server_lock` (the session lock's
/// descriptor, for an importer that takes it) in a message of its own, and
/// waits for the importer to restore the panes.
#[cfg(unix)]
pub(crate) fn send_fds_and_wait_restored(
    stream: &mut UnixStream,
    fds: &[RawFd],
    transport: FdTransport,
    server_lock: Option<RawFd>,
) -> io::Result<()> {
    send_fds(stream, fds, transport)?;
    if let Some(lock) = server_lock {
        send_fd_batch(stream, &[lock])?;
    }

    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    let restored = read_line_unbuffered(&mut *stream)?;
    if restored.trim_end() != "restored" {
        return Err(io::Error::other(
            "handoff import did not report restored runtimes",
        ));
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn wait_ready(stream: &mut UnixStream) -> io::Result<()> {
    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    let ready = read_line_unbuffered(&mut *stream)?;
    if ready.trim_end() != "ready" {
        return Err(io::Error::other("handoff import did not report ready"));
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn report_committed(stream: &mut UnixStream) -> io::Result<()> {
    stream.write_all(b"committed\n")?;
    stream.flush()
}

#[cfg(unix)]
pub(crate) fn wait_owned_ack(stream: &mut UnixStream) {
    if let Err(err) = stream.set_read_timeout(Some(OWNED_ACK_TIMEOUT)) {
        warn!(err = %err, "failed to set handoff ownership ack timeout");
        return;
    }
    match read_line_unbuffered(&mut *stream) {
        Ok(owned) if owned.trim_end() == "owned" => {}
        Ok(other) => {
            warn!(
                response = %other.trim_end(),
                "handoff import sent unexpected ownership ack after commit"
            );
        }
        Err(err) => {
            warn!(err = %err, "handoff import ownership ack was not received after commit");
        }
    }
}

#[cfg(unix)]
pub(crate) fn receive(socket_path: &Path, token: &str) -> io::Result<ReceivedHandoff> {
    let mut stream = UnixStream::connect(socket_path)?;
    stream.write_all(token.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let manifest_line = read_line_unbuffered(&mut stream)?;
    let manifest: HandoffManifest =
        serde_json::from_str(&manifest_line).map_err(io::Error::other)?;
    if manifest.version != HANDOFF_VERSION {
        return Err(io::Error::other(format!(
            "unsupported handoff version {}",
            manifest.version
        )));
    }
    if !crate::persist::snapshot_version_supported(manifest.snapshot.version) {
        return Err(io::Error::other(format!(
            "handoff snapshot version {} is newer than this server supports",
            manifest.snapshot.version
        )));
    }
    if manifest
        .expected_protocol
        .is_some_and(|protocol| protocol != crate::protocol::PROTOCOL_VERSION)
    {
        return Err(io::Error::other(format!(
            "handoff expected protocol {}, but this server speaks protocol {}",
            manifest.expected_protocol.unwrap_or_default(),
            crate::protocol::PROTOCOL_VERSION
        )));
    }
    if manifest
        .expected_version
        .as_deref()
        .is_some_and(|version| version != crate::build_info::version())
    {
        return Err(io::Error::other(format!(
            "handoff expected herdr v{}, but this server is v{}",
            manifest.expected_version.as_deref().unwrap_or("unknown"),
            crate::build_info::version()
        )));
    }
    stream.write_all(validated_line(&manifest).as_bytes())?;
    stream.flush()?;
    let fds = recv_fds(&stream, manifest.panes.len())?;
    let server_lock = if importer_takes_server_lock(&manifest) {
        match recv_server_lock(&stream) {
            Ok(lock) => Some(lock),
            Err(err) => {
                close_raw_fds(&fds);
                return Err(err);
            }
        }
    } else {
        None
    };
    Ok(ReceivedHandoff {
        manifest,
        fds,
        stream,
        server_lock,
    })
}

/// The session lock's descriptor, the one after the panes', made
/// close-on-exec at once so no pane program inherits it.
#[cfg(unix)]
fn recv_server_lock(stream: &UnixStream) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd as _;
    let fd = recv_fds(stream, 1)?
        .pop()
        .ok_or_else(|| io::Error::other("handoff sent no server lock descriptor"))?;
    // SAFETY: recvmsg just installed this descriptor; nothing else owns it.
    let lock = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
    crate::server::instance_lock::set_cloexec(fd)?;
    Ok(lock)
}

#[cfg(unix)]
pub(crate) fn report_restored(stream: &mut UnixStream) -> io::Result<()> {
    stream.write_all(b"restored\n")?;
    stream.flush()
}

#[cfg(unix)]
pub(crate) fn report_ready(stream: &mut UnixStream) -> io::Result<()> {
    stream.write_all(b"ready\n")?;
    stream.flush()
}

#[cfg(unix)]
pub(crate) fn wait_committed(stream: &mut UnixStream) -> io::Result<()> {
    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    let committed = read_line_unbuffered(&mut *stream)?;
    if committed.trim_end() != "committed" {
        return Err(io::Error::other("handoff source did not commit"));
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn report_owned(stream: &mut UnixStream) -> io::Result<()> {
    stream.write_all(b"owned\n")?;
    stream.flush()
}

#[cfg(unix)]
pub(crate) fn manifest_for(
    snapshot: crate::persist::SessionSnapshot,
    panes: Vec<crate::handoff_runtime::HandoffRuntimeState>,
    expected_protocol: Option<u32>,
    expected_version: Option<String>,
    api_window_title: Option<String>,
    client_size: Option<(u16, u16)>,
    host_shutdown_intent: Option<crate::platform::HostShutdownIntent>,
) -> HandoffManifest {
    HandoffManifest {
        version: HANDOFF_VERSION,
        source_version: crate::build_info::version(),
        source_protocol: crate::protocol::PROTOCOL_VERSION,
        expected_version,
        expected_protocol,
        snapshot,
        panes,
        api_window_title,
        client_size,
        announce_capabilities: true,
        host_shutdown_intent,
        server_lock: false,
    }
}

#[cfg(unix)]
fn accept_with_timeout(
    listener: &UnixListener,
    timeout: Duration,
) -> io::Result<(UnixStream, std::os::unix::net::SocketAddr)> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok(accepted) => return Ok(accepted),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "timed out waiting for handoff import connection",
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

#[cfg(unix)]
fn read_line_unbuffered(stream: &mut UnixStream) -> io::Result<String> {
    let mut bytes = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let read = match stream.read(&mut byte) {
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "handoff stream closed while reading line",
            ));
        }
        bytes.push(byte[0]);
        if byte[0] == b'\n' {
            return String::from_utf8(bytes)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err));
        }
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "handoff line exceeded maximum size",
            ));
        }
    }
}

#[cfg(unix)]
fn send_fds(stream: &UnixStream, fds: &[RawFd], transport: FdTransport) -> io::Result<()> {
    if transport == FdTransport::SingleMessage {
        return send_fd_batch(stream, fds);
    }
    for batch in fds.chunks(FDS_PER_MESSAGE) {
        send_fd_batch(stream, batch)?;
    }
    Ok(())
}

#[cfg(unix)]
fn send_fd_batch(stream: &UnixStream, fds: &[RawFd]) -> io::Result<()> {
    if fds.is_empty() {
        return Ok(());
    }
    let byte = *b"F";
    let iov = [libc::iovec {
        iov_base: byte.as_ptr() as *mut libc::c_void,
        iov_len: byte.len(),
    }];
    let fd_bytes = std::mem::size_of_val(fds);
    let mut control = vec![0u8; unsafe { libc::CMSG_SPACE(fd_bytes as u32) as usize }];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = iov.as_ptr() as *mut libc::iovec;
    msg.msg_iovlen = iov.len() as _;
    msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
    msg.msg_controllen = control.len() as _;

    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        if cmsg.is_null() {
            return Err(io::Error::other("failed to allocate fd control message"));
        }
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(fd_bytes as u32) as _;
        std::ptr::copy_nonoverlapping(fds.as_ptr() as *const u8, libc::CMSG_DATA(cmsg), fd_bytes);
        if libc::sendmsg(stream.as_raw_fd(), &msg, 0) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn close_raw_fds(fds: &[RawFd]) {
    for fd in fds {
        let _ = unsafe { libc::close(*fd) };
    }
}

#[cfg(unix)]
fn recv_fds(stream: &UnixStream, expected: usize) -> io::Result<Vec<RawFd>> {
    let mut out: Vec<RawFd> = Vec::with_capacity(expected);
    while out.len() < expected {
        // Room for every remaining descriptor: a pre-batching exporter sends
        // them all in one message, and a smaller buffer would truncate it.
        let wanted = expected - out.len();
        let batch = match recv_fd_batch(stream, wanted) {
            Ok(batch) => batch,
            Err(err) => {
                close_raw_fds(&out);
                return Err(err);
            }
        };
        if batch.is_empty() {
            let received = out.len();
            close_raw_fds(&out);
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "handoff stream closed after {received} of {expected} pane file descriptors"
                ),
            ));
        }
        // Close-on-exec at once: a program spawned while the session restores
        // (a pending agent resume) must not inherit the masters of panes whose
        // actors have not started yet. The vendored portable-pty child closes
        // stray descriptors, but other spawns do not.
        if let Err(err) = batch
            .iter()
            .try_for_each(|fd| crate::server::instance_lock::set_cloexec(*fd))
        {
            close_raw_fds(&batch);
            close_raw_fds(&out);
            return Err(err);
        }
        out.extend(batch);
    }
    Ok(out)
}

#[cfg(unix)]
fn recv_fd_batch(stream: &UnixStream, wanted: usize) -> io::Result<Vec<RawFd>> {
    let mut byte = [0u8; 1];
    let mut iov = [libc::iovec {
        iov_base: byte.as_mut_ptr() as *mut libc::c_void,
        iov_len: byte.len(),
    }];
    let fd_bytes = wanted * std::mem::size_of::<RawFd>();
    let mut control = vec![0u8; unsafe { libc::CMSG_SPACE(fd_bytes as u32) as usize }];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = iov.as_mut_ptr();
    msg.msg_iovlen = iov.len() as _;
    msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
    msg.msg_controllen = control.len() as _;

    let read = loop {
        msg.msg_controllen = control.len() as _;
        let read = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut msg, 0) };
        if read >= 0 {
            break read;
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    };

    let mut out = Vec::new();
    unsafe {
        let control_end = control.as_ptr() as usize + msg.msg_controllen as usize;
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(cmsg);
                // Bound the payload by both the header's own length and the
                // bytes the kernel wrote into `control`, so the read below can
                // never run past the buffer.
                let available = control_end.saturating_sub(data as usize);
                let data_len = ((*cmsg).cmsg_len as usize)
                    .saturating_sub(libc::CMSG_LEN(0) as usize)
                    .min(available);
                let count = data_len / std::mem::size_of::<RawFd>();
                let data = data as *const RawFd;
                for idx in 0..count {
                    out.push(*data.add(idx));
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
    }

    // Truncation means the kernel closed the descriptors that did not fit, so
    // the batch is unrecoverable rather than merely short.
    if msg.msg_flags & libc::MSG_CTRUNC != 0 {
        close_raw_fds(&out);
        return Err(io::Error::other("handoff fd control message was truncated"));
    }
    if read == 0 {
        close_raw_fds(&out);
        return Ok(Vec::new());
    }
    if out.len() > wanted {
        let received = out.len();
        close_raw_fds(&out);
        return Err(io::Error::other(format!(
            "handoff fd message carried {received} descriptors, expected at most {wanted}"
        )));
    }
    if out.is_empty() {
        return Err(io::Error::other("handoff fd message missing SCM_RIGHTS"));
    }
    Ok(out)
}

#[cfg(unix)]
pub(crate) fn log_import_result(panes: usize) {
    info!(panes, "handoff import ready");
}

/// The one-shot file through which a live handoff's caller asks the new server
/// to move to the per-user macOS context. It sits beside the handoff socket, and
/// the importer (the new build) reads it, so the request works even when the old
/// server is a build that knows nothing about it
/// (fork issue 226).
#[cfg(unix)]
const USER_CONTEXT_REQUEST_FILE: &str = "herdr-handoff-user-context";
/// A request older than this belongs to a handoff that never started.
#[cfg(unix)]
const USER_CONTEXT_REQUEST_MAX_AGE: Duration = Duration::from_secs(120);

#[cfg(unix)]
pub(crate) fn user_context_request_path(data_dir: &Path) -> PathBuf {
    data_dir.join(USER_CONTEXT_REQUEST_FILE)
}

/// Leaves the request for the next handoff import in `data_dir`.
#[cfg(unix)]
pub(crate) fn request_user_context(data_dir: &Path) -> io::Result<PathBuf> {
    let path = user_context_request_path(data_dir);
    std::fs::create_dir_all(data_dir)?;
    std::fs::write(&path, b"user\n")?;
    Ok(path)
}

/// Consumes a fresh request left beside `socket_path`. Called by the importer
/// before logging starts, so it stays silent.
#[cfg(unix)]
pub(crate) fn take_user_context_request(socket_path: &Path) -> bool {
    let Some(dir) = socket_path.parent() else {
        return false;
    };
    let path = user_context_request_path(dir);
    let fresh = user_context_request_is_fresh(&path);
    // A stale request is removed too, so it cannot apply to a later handoff.
    let removed = std::fs::remove_file(&path).is_ok();
    fresh && removed
}

/// Whether a fresh request waits beside `socket_path` for the importer the
/// old server starts there; it stays for the importer to take.
#[cfg(unix)]
pub(crate) fn user_context_request_pending(socket_path: &Path) -> bool {
    socket_path
        .parent()
        .is_some_and(|dir| user_context_request_is_fresh(&user_context_request_path(dir)))
}

#[cfg(unix)]
fn user_context_request_is_fresh(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age <= USER_CONTEXT_REQUEST_MAX_AGE)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const OWN_PID: u32 = 100;

    use crate::platform::ProcessIdentity;

    const PEER: u32 = 4242;
    const STARTED: u64 = 7;

    fn peer(pid: u32, identity: Option<ProcessIdentity>) -> Option<HandoffPeer> {
        Some(HandoffPeer { pid, identity })
    }

    /// A session leader as it was when it showed the token.
    fn leader(pid: u32) -> Option<ProcessIdentity> {
        Some(ProcessIdentity {
            session: pid,
            started: STARTED,
        })
    }

    #[test]
    fn a_launchd_replacement_is_rolled_back_by_its_socket_peer() {
        let server = ImportServer::from_spawn(0).with_peer(peer(PEER, leader(PEER)));
        assert_eq!(server.pid(), Some(PEER));
        assert_eq!(rollback_for(server, OWN_PID, leader), Rollback::Kill(PEER));
    }

    #[test]
    fn a_child_replacement_keeps_its_spawn_pid() {
        let server = ImportServer::from_spawn(77).with_peer(peer(PEER, leader(PEER)));
        assert_eq!(
            rollback_for(server, OWN_PID, leader),
            Rollback::KillAndReap(77)
        );
    }

    /// Security review H1: a pid reused by another session leader, or one
    /// whose identity is not known, is never signalled.
    #[test]
    fn rollback_signals_no_process_it_cannot_identify_as_the_replacement() {
        let unknown = ImportServer::from_spawn(0);
        assert_eq!(
            rollback_for(unknown, OWN_PID, leader),
            Rollback::Leave(None)
        );
        let connected = ImportServer::from_spawn(0).with_peer(peer(PEER, leader(PEER)));
        let reused = |pid| {
            Some(ProcessIdentity {
                session: pid,
                started: STARTED + 1,
            })
        };
        assert_eq!(
            rollback_for(connected, OWN_PID, reused),
            Rollback::Leave(Some(PEER)),
            "the same pid and session with a later start is another process"
        );
        let in_another_session = |_| {
            Some(ProcessIdentity {
                session: 1,
                started: STARTED,
            })
        };
        assert_eq!(
            rollback_for(connected, OWN_PID, in_another_session),
            Rollback::Leave(Some(PEER))
        );
        assert_eq!(
            rollback_for(connected, OWN_PID, |_| None),
            Rollback::Leave(Some(PEER)),
            "gone, or unreadable now"
        );
        let never_identified = ImportServer::from_spawn(0).with_peer(peer(PEER, None));
        assert_eq!(
            rollback_for(never_identified, OWN_PID, leader),
            Rollback::Leave(Some(PEER)),
            "unreadable when it connected"
        );
        let not_a_leader = ImportServer::from_spawn(0).with_peer(peer(
            PEER,
            Some(ProcessIdentity {
                session: 1,
                started: STARTED,
            }),
        ));
        assert_eq!(
            rollback_for(not_a_leader, OWN_PID, |_| Some(ProcessIdentity {
                session: 1,
                started: STARTED,
            })),
            Rollback::Leave(Some(PEER))
        );
        let ourselves = ImportServer::from_spawn(0).with_peer(peer(OWN_PID, leader(OWN_PID)));
        assert_eq!(
            rollback_for(ourselves, OWN_PID, leader),
            Rollback::Leave(Some(OWN_PID))
        );
    }

    #[test]
    fn a_handoff_peer_is_identified_when_it_connects() {
        let (ours, _theirs) = UnixStream::pair().expect("socket pair");
        let peer = HandoffPeer::of(&ours).expect("the peer pid is readable");
        assert_eq!(peer.pid, std::process::id());
        assert_eq!(
            peer.identity,
            ProcessIdentity::of(std::process::id()),
            "its session and start time are recorded"
        );
        assert!(peer.identity.is_some());
    }

    /// A rollback to an older build leaves it holding a token variable for
    /// life; its next handoff passes a fresh token as the argument.
    #[test]
    fn a_fresh_argument_token_wins_over_a_stale_environment_one() {
        let args: Vec<String> = [
            "herdr",
            "server",
            "--handoff-import",
            "/tmp/h.sock",
            "fresh",
        ]
        .map(String::from)
        .into();
        std::env::set_var(IMPORT_TOKEN_ENV, "stale");
        assert_eq!(take_import_token(&args).as_deref(), Some("fresh"));
        assert!(
            std::env::var_os(IMPORT_TOKEN_ENV).is_none(),
            "taken out of the environment"
        );
    }

    /// Security review H5: the token is in the replacement's environment,
    /// never its arguments, and the replacement takes it out again.
    #[test]
    fn the_import_token_travels_in_the_environment() {
        let older = handoff_import_command(
            Path::new("/bin/herdr"),
            Path::new("/tmp/h.sock"),
            "secret",
            false,
        );
        assert_eq!(
            older.get_args().last(),
            Some("secret".as_ref()),
            "a build that reads only the argument still gets it"
        );
        assert!(
            older
                .get_envs()
                .all(|(key, value)| key != IMPORT_TOKEN_ENV || value.is_none()),
            "an older target never gets the variable it would keep for life"
        );
        let command = handoff_import_command(
            Path::new("/bin/herdr"),
            Path::new("/tmp/h.sock"),
            "secret",
            true,
        );
        assert!(
            command.get_args().all(|arg| arg != "secret"),
            "{:?}",
            command.get_args().collect::<Vec<_>>()
        );
        assert!(command
            .get_envs()
            .any(|(key, value)| key == IMPORT_TOKEN_ENV && value == Some("secret".as_ref())));

        let args: Vec<String> = ["herdr", "server", "--handoff-import", "/tmp/h.sock"]
            .map(String::from)
            .into();
        std::env::set_var(IMPORT_TOKEN_ENV, "secret");
        assert_eq!(take_import_token(&args).as_deref(), Some("secret"));
        assert_eq!(
            std::env::var_os(IMPORT_TOKEN_ENV),
            None,
            "panes never see it"
        );

        let mut from_older_exporter = args;
        from_older_exporter.push("argv-token".into());
        assert_eq!(
            take_import_token(&from_older_exporter).as_deref(),
            Some("argv-token")
        );
        assert_eq!(take_import_token(&from_older_exporter[..4]), None);
    }

    fn request_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("herdr-user-context-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_user_context_request_is_taken_once_by_the_next_import() {
        let dir = request_dir("once");
        let socket = dir.join("herdr-handoff-123.sock");
        assert!(!take_user_context_request(&socket), "no request yet");
        assert!(!user_context_request_pending(&socket));
        request_user_context(&dir).unwrap();
        // The old server sees it without taking it from the importer.
        assert!(user_context_request_pending(&socket));
        assert!(take_user_context_request(&socket));
        assert!(!take_user_context_request(&socket), "consumed");
        assert!(!user_context_request_pending(&socket));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_user_context_request_is_discarded() {
        let dir = request_dir("stale");
        let path = request_user_context(&dir).unwrap();
        let old = std::time::SystemTime::now() - USER_CONTEXT_REQUEST_MAX_AGE * 2;
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(!take_user_context_request(
            &dir.join("herdr-handoff-1.sock")
        ));
        assert!(
            !path.exists(),
            "a stale request must not wait for a later handoff"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn empty_snapshot() -> crate::persist::SessionSnapshot {
        crate::persist::SessionSnapshot {
            version: 0,
            workspaces: Vec::new(),
            active: None,
            selected: 0,
            sidebar_width: None,
            sidebar_section_split: None,
            collapsed_space_keys: Default::default(),
            last_client_size: None,
        }
    }

    /// `n` real descriptors (all on /dev/null), as a handoff moves pane PTYs.
    /// Both ends of a transfer hold up to `n` at once, so callers keep `2 * n`
    /// under macOS's default limit of 256 open descriptors.
    fn dev_null_fds(n: usize) -> Vec<RawFd> {
        use std::os::fd::IntoRawFd;
        (0..n)
            .map(|_| {
                std::fs::File::open("/dev/null")
                    .expect("/dev/null should open")
                    .into_raw_fd()
            })
            .collect()
    }

    /// The pre-batching importer's receive (fork 26537d32), kept verbatim in
    /// behaviour: one recvmsg that must carry every descriptor.
    fn pre_batching_recv_fds(stream: &UnixStream, expected: usize) -> io::Result<Vec<RawFd>> {
        let mut byte = [0u8; 1];
        let mut iov = [libc::iovec {
            iov_base: byte.as_mut_ptr() as *mut libc::c_void,
            iov_len: byte.len(),
        }];
        let fd_bytes = expected * std::mem::size_of::<RawFd>();
        let mut control = vec![0u8; unsafe { libc::CMSG_SPACE(fd_bytes as u32) as usize }];
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = iov.as_mut_ptr();
        msg.msg_iovlen = iov.len() as _;
        msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = control.len() as _;
        if unsafe { libc::recvmsg(stream.as_raw_fd(), &mut msg, 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        if msg.msg_flags & libc::MSG_CTRUNC != 0 {
            return Err(io::Error::other("handoff fd control message was truncated"));
        }
        let mut out = Vec::new();
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            if !cmsg.is_null() {
                let data_len =
                    ((*cmsg).cmsg_len as usize).saturating_sub(libc::CMSG_LEN(0) as usize);
                let data = libc::CMSG_DATA(cmsg) as *const RawFd;
                for idx in 0..data_len / std::mem::size_of::<RawFd>() {
                    out.push(*data.add(idx));
                }
            }
        }
        if out.len() != expected {
            close_raw_fds(&out);
            return Err(io::Error::other(format!(
                "expected {expected} handoff fds, received fewer"
            )));
        }
        Ok(out)
    }

    /// Send `n` descriptors with `send` and receive them with `recv` over a
    /// socket pair; the count received, or the receiver's error.
    fn transfer(
        n: usize,
        send: impl FnOnce(&UnixStream, &[RawFd]) -> io::Result<()> + Send + 'static,
        recv: impl FnOnce(&UnixStream, usize) -> io::Result<Vec<RawFd>>,
    ) -> io::Result<usize> {
        let (sender, receiver) = UnixStream::pair().expect("socket pair");
        let fds = dev_null_fds(n);
        let sending = std::thread::spawn(move || {
            let result = send(&sender, &fds);
            close_raw_fds(&fds);
            result
        });
        let received = recv(&receiver, n);
        sending
            .join()
            .expect("sender thread")
            .expect("send should succeed");
        let received = received?;
        close_raw_fds(&received);
        Ok(received.len())
    }

    #[test]
    fn a_pre_batching_importer_with_too_many_panes_is_refused_before_any_descriptor_moves() {
        let panes = SINGLE_MESSAGE_FD_LIMIT + 1;
        let err = fd_transport_for("validated\n", panes, false)
            .expect_err("an importer that takes one message cannot take this many");
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
        let reason = err.to_string();
        assert!(
            reason.contains("can't receive more than 253 panes")
                && reason.contains("this session has 254")
                && reason.contains("close 1 pane ")
                && reason.contains("hand off to a newer build"),
            "{reason}"
        );
        // The refusal is the validation step's answer: accept_and_validate_on
        // returns it, so the exporter rolls back before send_fds runs.
        assert!(fd_transport_for("validated\n", SINGLE_MESSAGE_FD_LIMIT, false).is_ok());
    }

    #[test]
    fn a_pre_batching_importer_takes_more_than_one_batch_in_a_single_message() {
        let panes = FDS_PER_MESSAGE + 1;
        assert_eq!(
            fd_transport_for("validated\n", panes, false).unwrap(),
            FdTransport::SingleMessage
        );
        let moved = transfer(
            panes,
            |stream, fds| send_fds(stream, fds, FdTransport::SingleMessage),
            pre_batching_recv_fds,
        )
        .expect("an old importer receives every pane in one message");
        assert_eq!(moved, panes);
    }

    #[test]
    fn the_batched_transport_is_what_breaks_a_pre_batching_importer() {
        // The mismatch this negotiation exists for: batches reach a single
        // recvmsg as only their first message.
        let err = transfer(
            FDS_PER_MESSAGE + 1,
            |stream, fds| send_fds(stream, fds, FdTransport::Batches),
            pre_batching_recv_fds,
        )
        .expect_err("an old importer cannot take batches");
        assert!(err.to_string().contains("received fewer"), "{err}");
    }

    #[test]
    fn importers_that_announce_batches_take_any_number_of_panes() {
        // Past the single-message limit the capability is all that matters.
        assert_eq!(
            fd_transport_for(
                "validated fd-batches\n",
                SINGLE_MESSAGE_FD_LIMIT + 47,
                false
            )
            .unwrap(),
            FdTransport::Batches
        );
        // Two batches and part of a third, staying under macOS's default
        // limit of 256 open descriptors for both ends together.
        let panes = FDS_PER_MESSAGE + 36;
        let moved = transfer(
            panes,
            |stream, fds| send_fds(stream, fds, FdTransport::Batches),
            recv_fds,
        )
        .expect("new to new moves every batch");
        assert_eq!(moved, panes);
    }

    /// Fork issue 384: a received pane master is close-on-exec before any
    /// pane actor starts, so a program spawned during restore does not inherit it.
    #[test]
    fn received_pane_descriptors_are_close_on_exec() {
        let (sender, receiver) = UnixStream::pair().expect("socket pair");
        let fds = dev_null_fds(3);
        // The senders' descriptors are plain; only the receiver sets the flag.
        send_fds(&sender, &fds, FdTransport::Batches).expect("send");
        let received = recv_fds(&receiver, fds.len()).expect("receive");
        close_raw_fds(&fds);
        assert_eq!(received.len(), 3);
        for fd in &received {
            // SAFETY: fcntl on a descriptor this test owns.
            let flags = unsafe { libc::fcntl(*fd, libc::F_GETFD) };
            assert!(flags >= 0, "fd {fd} is open");
            assert_ne!(flags & libc::FD_CLOEXEC, 0, "fd {fd} flags {flags:#x}");
        }
        close_raw_fds(&received);
    }

    #[test]
    fn a_pre_batching_exporter_reaches_a_new_importer_above_one_batch() {
        // The old exporter sent every descriptor in one message.
        let panes = FDS_PER_MESSAGE + 36;
        let moved = transfer(panes, send_fd_batch, recv_fds)
            .expect("a new importer has room for an old exporter's single message");
        assert_eq!(moved, panes);
    }

    #[test]
    fn up_to_one_batch_moves_both_ways_as_before() {
        let panes = FDS_PER_MESSAGE;
        let new_to_old = transfer(
            panes,
            |stream, fds| send_fds(stream, fds, FdTransport::SingleMessage),
            pre_batching_recv_fds,
        )
        .unwrap();
        let old_to_new = transfer(panes, send_fd_batch, recv_fds).unwrap();
        let new_to_new = transfer(
            panes,
            |stream, fds| send_fds(stream, fds, FdTransport::Batches),
            recv_fds,
        )
        .unwrap();
        assert_eq!((new_to_old, old_to_new, new_to_new), (panes, panes, panes));
    }

    #[test]
    fn the_importer_announces_batches_only_when_the_exporter_asks() {
        let manifest = manifest_for(empty_snapshot(), Vec::new(), None, None, None, None, None);
        assert!(manifest.announce_capabilities);
        assert_eq!(validated_line(&manifest), "validated fd-batches\n");

        // An exporter from before the field sends a manifest without it; the
        // importer answers the bare line that exporter checks for.
        let mut value = serde_json::to_value(&manifest).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("announce_capabilities");
        let older: HandoffManifest = serde_json::from_value(value).unwrap();
        assert!(!older.announce_capabilities);
        assert_eq!(validated_line(&older), "validated\n");

        assert!(fd_transport_for("ready\n", 1, true).is_err());
    }

    /// Fork issue 319: the importer takes the session lock only when the
    /// manifest offers it, and an exporter from before the field offers none.
    #[test]
    fn the_importer_takes_the_server_lock_only_when_it_is_offered() {
        let mut manifest = manifest_for(empty_snapshot(), Vec::new(), None, None, None, None, None);
        assert!(!manifest.server_lock);
        manifest.server_lock = true;
        assert_eq!(
            validated_line(&manifest),
            "validated fd-batches server-lock\n"
        );
        let mut value = serde_json::to_value(&manifest).unwrap();
        value.as_object_mut().unwrap().remove("server_lock");
        let older: HandoffManifest = serde_json::from_value(value).unwrap();
        assert!(!older.server_lock);
        assert_eq!(validated_line(&older), "validated fd-batches\n");
    }

    /// Fork issue 319: the handshake passes the old server's session lock to
    /// the importer after the panes, as the same open file, so the lock stays
    /// held when the old server's descriptor closes (a commit) and when the
    /// importer's does (a rollback), with no moment in which a third server
    /// could take it.
    #[test]
    fn a_live_handoff_passes_the_session_lock_with_the_panes() {
        use std::os::fd::AsRawFd as _;
        // Short: the handoff socket's path must fit in a sockaddr_un.
        let dir = PathBuf::from(format!("/tmp/hh319-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("herdr-server.lock");
        let old_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        old_lock.try_lock().expect("the old server takes the lock");

        let socket = dir.join("handoff.sock");
        let listener = bind_listener(&socket).unwrap();
        let mut manifest = manifest_for(empty_snapshot(), Vec::new(), None, None, None, None, None);
        let pane: crate::handoff_runtime::HandoffRuntimeState = serde_json::from_value(
            serde_json::json!({"pane_id": 1, "child_pid": 0, "rows": 24, "cols": 80,
                "cell_width_px": 0, "cell_height_px": 0}),
        )
        .unwrap();
        manifest.panes = vec![pane; 2];
        manifest.server_lock = true;
        let importer_socket = socket.clone();
        let importer = std::thread::spawn(move || {
            let mut received = receive(&importer_socket, "token").unwrap();
            report_restored(&mut received.stream).unwrap();
            let pane_fds = received.fds.len();
            close_raw_fds(&received.fds);
            (pane_fds, received.server_lock)
        });
        let (mut stream, validated) =
            accept_and_validate_on(listener, &socket, "token", &manifest, true).unwrap();
        assert!(validated.takes_server_lock);
        let panes = dev_null_fds(2);
        send_fds_and_wait_restored(
            &mut stream,
            &panes,
            validated.transport,
            Some(old_lock.as_raw_fd()),
        )
        .unwrap();
        close_raw_fds(&panes);
        let (pane_fds, passed) = importer.join().unwrap();
        assert_eq!(pane_fds, 2, "the panes arrive as before");
        let passed = passed.expect("the importer has the lock");
        // SAFETY: fcntl on a descriptor this test owns.
        let flags = unsafe { libc::fcntl(passed.as_raw_fd(), libc::F_GETFD) };
        assert!(
            flags >= 0 && flags & libc::FD_CLOEXEC != 0,
            "no pane program inherits the lock"
        );

        let third_server = || {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&lock_path)
                .unwrap()
                .try_lock()
                .is_ok()
        };
        drop(old_lock);
        assert!(
            !third_server(),
            "the importer holds it once the old server is gone"
        );
        drop(passed);
        assert!(third_server(), "the lock goes with its last holder");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The handoff socket is owner-only from the moment it exists, whatever
    /// the server's umask, as the pane-job socket is.
    #[test]
    fn the_handoff_socket_is_owner_only_when_bound() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("herdr-handoff-291-bind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("handoff.sock");
        // SAFETY: swaps this test process's mask; restored below.
        let umask = unsafe { libc::umask(0) };
        let bound = bind_listener(&socket);
        unsafe { libc::umask(umask) };
        let _listener = bound.unwrap();
        let mode = std::fs::metadata(&socket).unwrap().permissions().mode();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(mode & 0o077, 0, "mode {mode:o}");
    }

    #[test]
    fn a_connection_from_another_user_is_refused_before_the_token_is_read() {
        let dir = std::env::temp_dir().join(format!("herdr-handoff-291-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("handoff.sock");
        let listener = bind_listener(&socket).unwrap();
        let manifest = manifest_for(empty_snapshot(), Vec::new(), None, None, None, None, None);
        let importer_socket = socket.clone();
        let importer = std::thread::spawn(move || receive(&importer_socket, "token"));

        // SAFETY: getuid has no preconditions.
        let not_us = unsafe { libc::getuid() }.wrapping_add(1);
        let err = accept_and_validate_as(listener, &socket, "token", &manifest, true, not_us)
            .expect_err("the importer's uid is not the one the server serves");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err}");
        assert!(
            err.to_string().contains("another user"),
            "not the token check: {err}"
        );
        assert!(importer.join().unwrap().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fork issue 383: an importer refuses a snapshot newer than it reads,
    /// so the exporter rolls back instead of a downgrade dropping fields.
    #[test]
    fn the_importer_refuses_a_snapshot_newer_than_it_supports() {
        for (offset, accepted) in [(-1_i64, true), (0, true), (1, false)] {
            let dir = std::env::temp_dir()
                .join(format!("herdr-handoff-383-{}-{offset}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let socket = dir.join("handoff.sock");
            let listener = bind_listener(&socket).unwrap();
            let mut snapshot = empty_snapshot();
            snapshot.version =
                u32::try_from(i64::from(crate::persist::SNAPSHOT_VERSION_FOR_TEST) + offset)
                    .unwrap();
            let manifest = manifest_for(snapshot, Vec::new(), None, None, None, None, None);
            let importer_socket = socket.clone();
            let importer = std::thread::spawn(move || receive(&importer_socket, "token"));
            let exported = accept_and_validate_on(listener, &socket, "token", &manifest, true);
            let imported = importer.join().unwrap();
            if accepted {
                assert!(exported.is_ok(), "offset {offset}: {:?}", exported.err());
                assert!(imported.is_ok(), "offset {offset}");
            } else {
                let err = imported.err().expect("a newer snapshot is refused");
                assert!(
                    err.to_string().contains("newer than this server supports"),
                    "{err}"
                );
                assert!(exported.is_err(), "the exporter sees no validation");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn an_importer_with_the_wrong_token_is_refused_and_is_sent_no_manifest() {
        let dir = std::env::temp_dir().join(format!("herdr-handoff-386-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("handoff.sock");
        let listener = bind_listener(&socket).unwrap();
        let manifest = manifest_for(empty_snapshot(), Vec::new(), None, None, None, None, None);
        let importer_socket = socket.clone();
        // The importer shows the wrong token, then reads whatever the
        // exporter sends until it closes the connection.
        let importer = std::thread::spawn(move || -> io::Result<Vec<u8>> {
            let mut stream = UnixStream::connect(&importer_socket)?;
            stream.write_all(b"wrong-token\n")?;
            stream.flush()?;
            let mut received = Vec::new();
            stream.read_to_end(&mut received)?;
            Ok(received)
        });

        let err = accept_and_validate_on(listener, &socket, "token", &manifest, true)
            .expect_err("a wrong token must not be accepted");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err}");
        assert!(err.to_string().contains("token mismatch"), "{err}");
        let received = importer.join().unwrap().unwrap();
        assert!(
            received.is_empty(),
            "the manifest (session cwds, argv, resume plans) must not reach a peer with the wrong token, got {} bytes",
            received.len()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_handshake_negotiates_the_transport_end_to_end() {
        // (importer announces, its version batches, transport expected)
        for (announcing_importer, version_batches, expected) in [
            (true, false, FdTransport::Batches),
            (false, true, FdTransport::Batches),
            (false, false, FdTransport::SingleMessage),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "herdr-handoff-190-{}-{announcing_importer}-{version_batches}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let socket = dir.join("handoff.sock");
            let listener = bind_listener(&socket).unwrap();
            let manifest = manifest_for(empty_snapshot(), Vec::new(), None, None, None, None, None);
            let importer_socket = socket.clone();
            let importer = std::thread::spawn(move || {
                if announcing_importer {
                    receive(&importer_socket, "token").map(|received| received.fds.len())
                } else {
                    // An importer from before the capability: it reads the
                    // manifest and answers the bare line whatever it asked.
                    let mut stream = UnixStream::connect(&importer_socket)?;
                    stream.write_all(b"token\n")?;
                    read_line_unbuffered(&mut stream)?;
                    stream.write_all(b"validated\n")?;
                    Ok(0)
                }
            });
            let (_stream, validated) =
                accept_and_validate_on(listener, &socket, "token", &manifest, version_batches)
                    .unwrap();
            assert_eq!(
                validated.transport, expected,
                "announcing_importer={announcing_importer} version_batches={version_batches}"
            );
            assert_eq!(importer.join().unwrap().unwrap(), 0);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// The importer of every batching build from before the capability
    /// (v0.9.1 up to this change): batches of at most 64 per recvmsg.
    fn pre_capability_batching_recv_fds(
        stream: &UnixStream,
        expected: usize,
    ) -> io::Result<Vec<RawFd>> {
        let mut out = Vec::new();
        while out.len() < expected {
            match recv_fd_batch(stream, (expected - out.len()).min(FDS_PER_MESSAGE)) {
                Ok(batch) if !batch.is_empty() => out.extend(batch),
                Ok(_) => {
                    close_raw_fds(&out);
                    return Err(io::Error::other("stream closed"));
                }
                Err(err) => {
                    close_raw_fds(&out);
                    return Err(err);
                }
            }
        }
        Ok(out)
    }

    #[test]
    fn a_batching_build_from_before_the_capability_still_gets_batches() {
        // Rolling back to a 0.9.3 beta: it answers a bare `validated` like a
        // pre-batching build, but its version says it batches.
        let panes = FDS_PER_MESSAGE + 6;
        assert_eq!(
            fd_transport_for("validated\n", panes, true).unwrap(),
            FdTransport::Batches
        );
        let moved = transfer(
            panes,
            |stream, fds| send_fds(stream, fds, FdTransport::Batches),
            pre_capability_batching_recv_fds,
        )
        .expect("a 0.9.3 importer takes batches");
        assert_eq!(moved, panes);
        // One message is what broke it: its 64-descriptor buffer truncates it.
        assert!(transfer(
            panes,
            |stream, fds| send_fds(stream, fds, FdTransport::SingleMessage),
            pre_capability_batching_recv_fds,
        )
        .is_err());
    }

    #[test]
    fn the_target_version_says_whether_it_batches() {
        for (output, batches) in [
            (Some("herdr 0.8.2-ac-beta.146-higuain\n"), false),
            (Some("herdr 0.8.2\n"), false),
            (Some("herdr 0.9.0\n"), false),
            (Some("herdr 0.9.1\n"), true),
            (Some("herdr 0.9.3-ac-beta.150-cuadrado\n"), true),
            (Some("herdr 1.0.0\n"), true),
            // herdr-max (fork issue 330): 0.10 is above 0.9.1, not below it.
            (Some("herdr 0.10.0\n"), true),
            (Some("herdr 0.10.0 (build 20261126-ab12cd3)\n"), true),
            // fork issue 331: the max build names itself herdr-max; the version is still read.
            (Some("herdr-max 0.11.0 (build 20261126-9d5a725)\n"), true),
            // The build id's digits are never the version: 20261126 would pass every floor, a
            // 0.9.0 build must still not batch.
            (Some("herdr-max 0.9.0 (build 20261126-9d5a725)\n"), false),
            (Some("herdr-max 0.9.0 (build 20261126)\n"), false),
            // Unknown counts as batching, the behaviour since v0.9.1.
            (Some("not a version\n"), true),
            (None, true),
        ] {
            assert_eq!(version_receives_batches(output), batches, "{output:?}");
        }
        assert!(probe_import_target(None).batches, "this build batches");
    }

    #[test]
    fn the_target_version_is_read_from_its_binary() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("herdr-handoff-190-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("herdr-old");
        std::fs::write(&old, "#!/bin/sh\necho herdr 0.8.2-ac-beta.146-higuain\n").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            probe_import_target(Some(&old)),
            ImportTarget {
                batches: false,
                token_in_env: false
            }
        );
        let current = dir.join("herdr-current");
        std::fs::write(
            &current,
            format!(
                "#!/bin/sh\necho herdr 0.9.5\n[ -n \"${HANDOFF_FEATURES_ENV}\" ] && echo '{HANDOFF_FEATURES}'\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            probe_import_target(Some(&current)),
            ImportTarget {
                batches: true,
                token_in_env: true
            },
            "it says so when asked"
        );
        let missing = dir.join("no-such-herdr");
        assert!(probe_version(&missing).is_none());
        assert_eq!(
            probe_import_target(Some(&missing)),
            ImportTarget {
                batches: true,
                token_in_env: false
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_handoff_carries_an_api_set_window_title() {
        let manifest = manifest_for(
            empty_snapshot(),
            Vec::new(),
            None,
            None,
            Some("deploying".to_string()),
            None,
            None,
        );

        assert_eq!(manifest.api_window_title.as_deref(), Some("deploying"));
    }

    #[test]
    fn a_handoff_carries_an_announced_host_shutdown() {
        let intent: crate::platform::HostShutdownIntent =
            serde_json::from_value(serde_json::json!({ "announced_at_ns": 42 }))
                .expect("intent should deserialize");
        let manifest = manifest_for(
            empty_snapshot(),
            Vec::new(),
            None,
            None,
            None,
            None,
            Some(intent),
        );
        let encoded = serde_json::to_vec(&manifest).expect("manifest should serialize");
        let decoded: HandoffManifest =
            serde_json::from_slice(&encoded).expect("manifest should deserialize");

        assert_eq!(decoded.host_shutdown_intent, Some(intent));
    }

    #[test]
    fn a_manifest_written_before_the_host_shutdown_field_still_loads() {
        let manifest = manifest_for(empty_snapshot(), Vec::new(), None, None, None, None, None);
        let mut value = serde_json::to_value(&manifest).expect("manifest should serialize");
        value
            .as_object_mut()
            .expect("manifest should be a json object")
            .remove("host_shutdown_intent");

        let older: HandoffManifest =
            serde_json::from_value(value).expect("an older manifest should still load");

        assert!(older.host_shutdown_intent.is_none());
    }

    #[test]
    fn an_older_server_imports_a_manifest_with_an_announced_host_shutdown() {
        /// The manifest as servers before `host_shutdown_intent` decode it,
        /// frozen here so the new field stays ignorable by them.
        #[derive(Deserialize)]
        #[allow(dead_code)] // Only decoding is under test.
        struct PreHostShutdownManifest {
            version: u32,
            source_version: String,
            source_protocol: u32,
            expected_version: Option<String>,
            expected_protocol: Option<u32>,
            snapshot: crate::persist::SessionSnapshot,
            panes: Vec<crate::handoff_runtime::HandoffRuntimeState>,
            #[serde(default)]
            api_window_title: Option<String>,
        }

        let intent: crate::platform::HostShutdownIntent =
            serde_json::from_value(serde_json::json!({ "announced_at_ns": 42 }))
                .expect("intent should deserialize");
        let manifest = manifest_for(
            empty_snapshot(),
            Vec::new(),
            None,
            None,
            Some("deploying".to_string()),
            None,
            Some(intent),
        );
        let encoded = serde_json::to_vec(&manifest).expect("manifest should serialize");

        let older: PreHostShutdownManifest =
            serde_json::from_slice(&encoded).expect("an older server should still load it");

        assert_eq!(older.version, HANDOFF_VERSION);
        assert_eq!(older.api_window_title.as_deref(), Some("deploying"));
    }

    #[test]
    fn a_manifest_written_before_the_title_field_still_loads() {
        let manifest = manifest_for(
            empty_snapshot(),
            Vec::new(),
            None,
            None,
            Some("deploying".to_string()),
            None,
            None,
        );
        let mut value = serde_json::to_value(&manifest).expect("manifest should serialize");
        value
            .as_object_mut()
            .expect("manifest should be a json object")
            .remove("api_window_title");

        let older: HandoffManifest =
            serde_json::from_value(value).expect("an older manifest should still load");

        assert!(older.api_window_title.is_none());
        assert!(older.client_size.is_none());
    }

    /// Fork issue 528: a live handoff keeps each space's icon and colour, and
    /// a server from before the field still loads the manifest.
    #[test]
    fn handoff_manifest_carries_space_appearance() {
        let mut snapshot: crate::persist::SessionSnapshot = serde_json::from_str(include_str!(
            "../../tests/fixtures/session/current-herdr-session.json"
        ))
        .expect("fixture should load");
        // Every pane's directory is missing, so the import starts no shell.
        let cwd = std::env::current_dir().expect("cwd");
        let missing = cwd.join("__herdr_missing_handoff_directory__");
        assert!(!missing.exists());
        for workspace in &mut snapshot.workspaces {
            workspace.identity_cwd = cwd.clone();
            for tab in &mut workspace.tabs {
                for pane in tab.panes.values_mut() {
                    pane.cwd = missing.clone();
                }
            }
        }
        let appearance = crate::workspace::SpaceAppearance {
            glyph: Some("🚀".into()),
            color: Some("#cba6f7".into()),
        };
        snapshot.workspaces[0].appearance = Some(appearance.clone());
        let manifest = manifest_for(snapshot, Vec::new(), None, None, None, None, None);
        let encoded = serde_json::to_vec(&manifest).expect("manifest should serialize");

        let decoded: HandoffManifest =
            serde_json::from_slice(&encoded).expect("manifest should deserialize");
        assert_eq!(
            decoded.snapshot.workspaces[0].appearance,
            Some(appearance.clone())
        );

        let (events, _rx) = tokio::sync::mpsc::channel(32);
        let (workspaces, _terminals, _runtimes) = crate::persist::restore_handoff(
            &decoded.snapshot,
            0,
            "/bin/sh",
            crate::config::ShellModeConfig::NonLogin,
            false,
            &mut std::collections::HashMap::new(),
            events,
            std::sync::Arc::new(tokio::sync::Notify::new()),
            std::sync::Arc::new(crate::render_signal::RenderSignal::new()),
        )
        .expect("the import should restore");
        assert_eq!(workspaces[0].appearance, Some(appearance));

        /// The space as servers before `appearance` decode it.
        #[derive(Deserialize)]
        #[allow(dead_code)] // Only decoding is under test.
        struct OlderWorkspace {
            id: Option<String>,
            pin_order: Option<u64>,
        }
        #[derive(Deserialize)]
        struct OlderSession {
            workspaces: Vec<OlderWorkspace>,
        }
        #[derive(Deserialize)]
        struct OlderManifest {
            snapshot: OlderSession,
        }
        let older: OlderManifest =
            serde_json::from_slice(&encoded).expect("an older server should still load it");
        assert_eq!(older.snapshot.workspaces.len(), workspaces.len());
    }

    #[test]
    fn a_handoff_carries_the_client_size() {
        let manifest = manifest_for(
            empty_snapshot(),
            Vec::new(),
            None,
            None,
            None,
            Some((310, 56)),
            None,
        );
        let value = serde_json::to_value(&manifest).expect("manifest should serialize");

        let loaded: HandoffManifest =
            serde_json::from_value(value).expect("the manifest should load back");

        assert_eq!(loaded.client_size, Some((310, 56)));
    }
}
