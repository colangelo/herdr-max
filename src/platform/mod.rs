//! Platform-specific process and filesystem operations.
//!
//! Centralizes OS-dependent behavior behind a clean boundary so core
//! modules don't scatter `#[cfg]` branches through product logic.

#[cfg(unix)]
pub(crate) mod core_link;
#[cfg(unix)]
pub(crate) mod ssh_agent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Native adapters construct only the event classifications their OS can report.
#[allow(dead_code)]
pub(crate) enum HostPowerEvent {
    Suspend,
    AutomaticResume,
    InteractiveResume,
    UnclassifiedResume,
}

pub(crate) struct HostPowerMonitor {
    events: tokio::sync::mpsc::UnboundedReceiver<HostPowerEvent>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl HostPowerMonitor {
    pub(crate) fn start(enabled: bool) -> Self {
        let (sender, events) = tokio::sync::mpsc::unbounded_channel();
        let task = if enabled {
            monitor_host_power(sender)
        } else {
            None
        };
        Self { events, task }
    }

    pub(crate) fn try_recv(&mut self) -> Option<HostPowerEvent> {
        self.events.try_recv().ok()
    }

    pub(crate) async fn recv(&mut self) -> HostPowerEvent {
        match self.events.recv().await {
            Some(event) => event,
            None => std::future::pending().await,
        }
    }
}

impl Drop for HostPowerMonitor {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn monitor_host_power(
    _sender: tokio::sync::mpsc::UnboundedSender<HostPowerEvent>,
) -> Option<tokio::task::JoinHandle<()>> {
    None
}

/// Nothing tells here when the network changes; the client waits for its next attempt.
#[cfg(not(target_os = "macos"))]
pub(crate) enum NetworkWatch {}

#[cfg(not(target_os = "macos"))]
impl NetworkWatch {
    pub(crate) fn start() -> Option<Self> {
        None
    }

    pub(crate) fn changed(&mut self) -> bool {
        match *self {}
    }
}

pub(crate) struct HostShutdownMonitor {
    task: Option<tokio::task::JoinHandle<()>>,
}

impl HostShutdownMonitor {
    pub(crate) fn start(
        requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
        intent: HostShutdownIntentCell,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let task = monitor_host_shutdown(requested, intent, wake);
        Self { task }
    }
}

impl Drop for HostShutdownMonitor {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// A restart or shutdown the host announced but has not committed to yet.
///
/// Live handoff carries it so a replacement server still recognizes the
/// commit point. The value is captured when the old server builds its handoff
/// manifest; announcements or cancellations that arrive after that and before
/// the replacement starts its monitor reach only the old server. Each handoff
/// phase may take up to 30 seconds, so that window can last tens of seconds.
/// Only macOS reports an intent; the timestamp is in its boot-wide monotonic
/// clock, which is shared by the old and new server processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HostShutdownIntent {
    announced_at_ns: u64,
}

/// The pending host shutdown intent shared by the server and its monitor.
// Windows has no live handoff and no announcement to record, so nothing reads it there.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Debug, Clone, Default)]
pub(crate) struct HostShutdownIntentCell(
    std::sync::Arc<std::sync::Mutex<Option<HostShutdownIntent>>>,
);

// Windows has no live handoff and no announcement to record, so nothing reads it there.
#[cfg_attr(windows, allow(dead_code))]
impl HostShutdownIntentCell {
    pub(crate) fn get(&self) -> Option<HostShutdownIntent> {
        *self.lock()
    }

    pub(crate) fn set(&self, intent: Option<HostShutdownIntent>) {
        *self.lock() = intent;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<HostShutdownIntent>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn monitor_host_shutdown(
    _requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _intent: HostShutdownIntentCell,
    _wake: impl Fn() + Send + Sync + 'static,
) -> Option<tokio::task::JoinHandle<()>> {
    None
}

#[cfg(not(windows))]
pub(crate) fn host_shutdown_in_progress() -> bool {
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundProcess {
    pub pid: u32,
    pub name: String,
    pub argv0: Option<String>,
    pub argv: Option<Vec<String>>,
    pub cmdline: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundJob {
    pub process_group_id: u32,
    pub processes: Vec<ForegroundProcess>,
}

/// A request from outside the process to stop the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerQuitSignal {
    #[cfg(unix)]
    Interrupt,
    #[cfg(unix)]
    Terminate,
    #[cfg(not(unix))]
    ConsoleControl,
}

impl std::fmt::Display for ServerQuitSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            #[cfg(unix)]
            Self::Interrupt => "SIGINT",
            #[cfg(unix)]
            Self::Terminate => "SIGTERM",
            #[cfg(not(unix))]
            Self::ConsoleControl => "console control event",
        })
    }
}

#[cfg(not(unix))]
pub(crate) fn spawn_server_signal_monitor(
    on_quit: impl Fn(ServerQuitSignal) + Send + Sync + 'static,
) {
    if let Err(err) = ctrlc::set_handler(move || on_quit(ServerQuitSignal::ConsoleControl)) {
        tracing::warn!(%err, "failed to install server stop handler");
    }
}

#[cfg(not(unix))]
pub(crate) fn ignore_server_hangup() {}

#[cfg(not(unix))]
pub(crate) fn local_stream_peer_description(_stream: &crate::ipc::LocalStream) -> Option<String> {
    None
}

#[cfg(not(unix))]
pub(crate) fn local_stream_peer_pid(_stream: &crate::ipc::LocalStream) -> Option<u32> {
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Hangup,
    Terminate,
    Kill,
}

/// Why a pane runtime ended, before application persistence policy is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildExitReason {
    Exited,
    Interrupted,
    /// Imported runtimes have no child wait handle in the replacement server.
    #[cfg(unix)]
    Handoff,
    /// The program ended without its own exit: the session ended its pane
    /// job (fork issue 288), or herdr-core's runtime ended it
    /// (openspec/changes/archive/2026-11-22-core-phase3, D1). The pane is kept and started
    /// again later.
    #[cfg(unix)]
    Suspended(SuspendCause),
    WaitFailed,
}

/// What ended a suspended pane's program, when the program did not end
/// itself (openspec/changes/archive/2026-11-22-core-phase3, D1).
// Windows has neither pane jobs nor the core backend, so nothing suspends there.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspendCause {
    /// Herdr Core's holder quit or crashed (`holder_lost`).
    HolderLost,
    /// The login session ended (`host_shutdown`).
    HostShutdown,
    /// Someone stopped Herdr Core (`server_stop`).
    CoreStopped,
    /// A core restart lost the program (`stopped_by_restart`).
    StoppedByRestart,
    /// Core no longer has the terminal and its program is gone.
    TerminalGone,
    /// Core shows another program at the pane's terminal than the one the
    /// pane attached to (fork issue 320): the pane left it alone.
    TerminalReplaced,
    /// The session ended the pane's macOS pane job (fork issue 288).
    PaneJobEnded,
}

impl SuspendCause {
    /// The cause as the API's `suspend_cause` names it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HolderLost => "holder_lost",
            Self::HostShutdown => "host_shutdown",
            Self::CoreStopped => "core_stopped",
            Self::StoppedByRestart => "stopped_by_restart",
            Self::TerminalGone => "terminal_gone",
            Self::TerminalReplaced => "terminal_replaced",
            Self::PaneJobEnded => "pane_job_ended",
        }
    }

    /// The cause `as_str` names; `None` for a name this build does not know.
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::HolderLost,
            Self::HostShutdown,
            Self::CoreStopped,
            Self::StoppedByRestart,
            Self::TerminalGone,
            Self::TerminalReplaced,
            Self::PaneJobEnded,
        ]
        .into_iter()
        .find(|cause| cause.as_str() == name)
    }
}

/// A process as herdr saw it: its pid and its start token, which tells it
/// apart from a later process that reuses the pid (core-phase3 D1a).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramIdentity {
    pub pid: u32,
    pub started: u64,
}

/// What tells that a pid is still the same program: the process, by its start
/// token, its group and its name. A program that replaces itself with another
/// one keeps the first two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessMark {
    pub started: u64,
    pub group: u32,
    pub name: String,
}

/// No mark where one look at the process table cannot give it.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn process_mark(_pid: u32) -> Option<ProcessMark> {
    None
}

/// What the process table says about a pid: its start token, that no
/// process has it, or nothing certain (a refused or failed probe). Only
/// `NoSuchProcess` proves a program gone (security review M3, Sol H6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessStart {
    Started(u64),
    // Only the Linux and macOS probes can tell a missing process.
    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    NoSuchProcess,
    Unknown,
}

impl ProcessStart {
    /// A fake process table's answer: a token, or no such process.
    #[cfg(test)]
    pub(crate) fn table(token: Option<u64>) -> Self {
        token.map_or(Self::NoSuchProcess, Self::Started)
    }

    pub(crate) fn token(self) -> Option<u64> {
        match self {
            Self::Started(token) => Some(token),
            Self::NoSuchProcess | Self::Unknown => None,
        }
    }
}

/// How a probe answers for `pid` now. Tests pass a fake process table.
pub(crate) type StartTokenLookup = fn(u32) -> ProcessStart;

/// When a process started, in unix seconds: unknown where the process table
/// is not read.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[cfg_attr(not(unix), allow(dead_code))]
pub fn process_started_at(_pid: u32) -> Option<f64> {
    None
}

/// Where the process table cannot tell a missing process from a failed
/// probe, no probe proves a program gone.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn process_start(pid: u32) -> ProcessStart {
    process_start_token(pid).map_or(ProcessStart::Unknown, ProcessStart::Started)
}

/// Now, as a start token, where a start token is a clock reading that can be
/// compared with it: only Windows creation times are. Elsewhere `None`; unix
/// sweeps tell a reused pid by its session (fork issue 409).
#[cfg(not(windows))]
pub fn start_token_now() -> Option<u64> {
    None
}

/// Whether a recorded program still runs. `Unknown` when it was never
/// recorded (pid 0) or the probe failed: such a program may run
/// (core-phase3 D1a, D2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgramLiveness {
    Runs,
    Gone,
    Unknown,
}

impl ProgramLiveness {
    /// The liveness as a log line says it.
    #[cfg(unix)]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Runs => "running",
            Self::Gone => "gone",
            Self::Unknown => "unknown",
        }
    }

    /// Together, a pane's program and the agent detection saw in it: one
    /// that runs wins, then one that may run. An agent never recorded adds
    /// nothing; a program never recorded may run.
    pub(crate) fn of_pane(
        program: Option<ProgramIdentity>,
        agent: Option<ProgramIdentity>,
        lookup: StartTokenLookup,
    ) -> Self {
        let program = ProgramIdentity::liveness(program, lookup);
        let agent = agent.map_or(Self::Gone, |agent| {
            ProgramIdentity::liveness(Some(agent), lookup)
        });
        match (program, agent) {
            (Self::Runs, _) | (_, Self::Runs) => Self::Runs,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Gone, Self::Gone) => Self::Gone,
        }
    }
}

impl ProgramIdentity {
    /// `pid` as it is now; `None` for pid 0 or when the probe has no token.
    pub(crate) fn of(pid: u32, lookup: StartTokenLookup) -> Option<Self> {
        (pid > 0)
            .then(|| lookup(pid).token())
            .flatten()
            .map(|started| Self { pid, started })
    }

    /// Gone only when no process has the pid or another process reuses it;
    /// a probe that fails says nothing (security review M3, Sol H6).
    pub(crate) fn liveness(identity: Option<Self>, lookup: StartTokenLookup) -> ProgramLiveness {
        let Some(identity) = identity else {
            return ProgramLiveness::Unknown;
        };
        match lookup(identity.pid) {
            ProcessStart::Started(token) if token == identity.started => ProgramLiveness::Runs,
            ProcessStart::Started(_) | ProcessStart::NoSuchProcess => ProgramLiveness::Gone,
            ProcessStart::Unknown => ProgramLiveness::Unknown,
        }
    }
}

impl ChildExitReason {
    pub(crate) fn requires_session_checkpoint(self) -> bool {
        match self {
            Self::Interrupted => true,
            #[cfg(unix)]
            Self::Handoff | Self::Suspended(_) => true,
            _ => false,
        }
    }

    /// Why the pane stays, suspended, instead of closing; `None` closes it.
    pub(crate) fn suspend_cause(self) -> Option<SuspendCause> {
        #[cfg(unix)]
        if let Self::Suspended(cause) = self {
            return Some(cause);
        }
        None
    }

    pub(crate) fn suspends_pane(self) -> bool {
        self.suspend_cause().is_some()
    }
}

#[cfg(unix)]
pub(crate) use unix_common::{
    classify_child_exit, poll_fd_readable, read_fd, shared_ssh_control_path,
};
#[cfg(target_os = "macos")]
pub(crate) use unix_common::{PANE_JOB_STOPPED, PANE_KEEPER_LOST};

// Tests inject their own probe because the recorded hangup is process-global.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn server_hangup_is_recent() -> bool {
    #[cfg(unix)]
    {
        unix_common::server_hangup_is_recent()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn classify_child_exit(_status: &portable_pty::ExitStatus) -> ChildExitReason {
    ChildExitReason::Exited
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn launch_executable() -> std::io::Result<std::path::PathBuf> {
    std::env::current_exe()
}

pub(crate) fn detached_custom_command_process(command: &str) -> std::process::Command {
    let mut process = detached_custom_command_process_platform(command);
    configure_background_command(&mut process);
    process
}

pub(crate) fn pane_custom_command_pty_builder(command: &str) -> portable_pty::CommandBuilder {
    pane_custom_command_pty_builder_platform(command)
}

pub(crate) fn apply_pane_runtime_marker(command: &mut portable_pty::CommandBuilder) {
    apply_pane_runtime_marker_platform(command);
}

pub(crate) fn prepare_paste_text_for_pty(text: String) -> String {
    prepare_paste_text_for_pty_platform(text)
}

pub(crate) fn plugin_runtime_path(path: &std::path::Path) -> std::path::PathBuf {
    plugin_runtime_path_platform(path)
}

pub(crate) fn normalize_cwd_for_launch(path: &std::path::Path) -> std::path::PathBuf {
    normalize_cwd_for_launch_platform(path)
}

#[cfg(not(windows))]
fn normalize_cwd_for_launch_platform(path: &std::path::Path) -> std::path::PathBuf {
    path.to_path_buf()
}

#[cfg(not(windows))]
fn plugin_runtime_path_platform(path: &std::path::Path) -> std::path::PathBuf {
    path.to_path_buf()
}

#[cfg(not(windows))]
fn prepare_paste_text_for_pty_platform(text: String) -> String {
    text
}

#[cfg(not(windows))]
pub(crate) fn terminal_title_for_presentation(title: &str) -> &str {
    title
}

#[cfg(not(windows))]
fn apply_pane_runtime_marker_platform(_command: &mut portable_pty::CommandBuilder) {}

pub(crate) fn configure_background_command(command: &mut std::process::Command) {
    configure_background_command_platform(command);
}

#[cfg(not(windows))]
fn configure_background_command_platform(_command: &mut std::process::Command) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlatformCapabilities {
    pub(crate) live_handoff: bool,
    pub(crate) direct_terminal_attach: bool,
    pub(crate) preserve_legacy_doubled_escape_input: bool,
}

pub(crate) const fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        live_handoff: cfg!(unix),
        direct_terminal_attach: cfg!(unix),
        preserve_legacy_doubled_escape_input: cfg!(target_os = "macos"),
    }
}

/// The byte the host terminal sends for Backspace according to the tty's erase
/// setting (e.g. `^H` for MobaXterm and PuTTY-style terminals), when known.
pub(crate) fn terminal_erase_byte() -> Option<u8> {
    #[cfg(unix)]
    return unix_common::terminal_erase_byte();
    #[cfg(not(unix))]
    None
}

/// Error kind marker for a terminal that momentarily has no usable grid.
///
/// A window drag can sample a zero-sized grid before the terminal settles, so
/// this is distinct from a real terminal failure. Startup still rejects it; the
/// resize watcher treats it as a transient sample instead of a dead terminal.
#[derive(Debug)]
pub(crate) struct ZeroSizedGridError;

impl std::fmt::Display for ZeroSizedGridError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("terminal reported a zero-sized grid")
    }
}

impl std::error::Error for ZeroSizedGridError {}

pub(crate) fn zero_sized_terminal_grid_error() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, ZeroSizedGridError)
}

/// Whether an error only means the terminal has no usable size yet, so a
/// resizing terminal should keep its last known geometry instead of detaching.
pub(crate) fn is_transient_terminal_grid_error(err: &std::io::Error) -> bool {
    err.get_ref()
        .is_some_and(|inner| inner.is::<ZeroSizedGridError>())
}

pub(crate) fn terminal_grid_size() -> std::io::Result<(u16, u16)> {
    #[cfg(unix)]
    let (cols, rows) = unix_common::read_terminal_grid_size()?;
    #[cfg(windows)]
    let (cols, rows) = windows::read_terminal_grid_size()?;
    #[cfg(not(any(unix, windows)))]
    let (cols, rows) = fallback::read_terminal_grid_size()?;

    if cols == 0 || rows == 0 {
        return Err(zero_sized_terminal_grid_error());
    }
    Ok((cols, rows))
}

#[cfg(unix)]
pub(crate) mod daemon_reaper;

#[cfg(not(any(windows, target_os = "macos")))]
pub fn launch_server_daemon_command(command: &mut std::process::Command) -> std::io::Result<u32> {
    spawn_reaped_daemon(command)
}

/// Spawns the daemon as a detached child of this process.
#[cfg(not(windows))]
fn spawn_reaped_daemon(command: &mut std::process::Command) -> std::io::Result<u32> {
    let pid = command.spawn().map(|child| child.id())?;
    // The server is detached but still our child: reap it when it exits, or a
    // client that outlives a live handoff keeps it as a zombie (issue 179).
    #[cfg(unix)]
    daemon_reaper::reap_when_it_exits(pid);
    Ok(pid)
}

/// Starts the daemon through launchd, so quitting the terminal app that
/// started it does not take the server down (herdr#4920). Over SSH, or when
/// launchd cannot carry the command exactly, it spawns a detached child.
/// Returns the child's pid, or 0 when launchd started it.
#[cfg(target_os = "macos")]
pub fn launch_server_daemon_command(command: &mut std::process::Command) -> std::io::Result<u32> {
    match macos::spawn_launchd_job(command) {
        Ok(_label) => Ok(0),
        Err(err) => {
            tracing::info!(%err, "starting the server directly instead of through launchd");
            spawn_reaped_daemon(command)
        }
    }
}

/// First step of a server process; see `launch_server_daemon_command`.
/// Returns a warning to log once logging is initialized.
#[cfg(target_os = "macos")]
pub(crate) fn leave_launcher_job() -> Option<String> {
    macos::leave_launchd_job()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn leave_launcher_job() -> Option<String> {
    None
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn prepare_server_process(
    _handoff_import: bool,
    _handoff_user_context: bool,
) -> std::io::Result<bool> {
    Ok(false)
}

/// Which macOS bootstrap a process runs under (fork issue 228).
// Only macOS reads a bootstrap, so elsewhere `Session` and `Unknown` are never built.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MacosServiceContext {
    /// The per-user bootstrap: outlives any login session, so it survives a logout.
    User,
    /// A login session's bootstrap (a GUI login or an ssh session): it dies with it.
    Session,
    /// The bootstrap could not be read, as when its session is already gone.
    Unknown,
}

impl MacosServiceContext {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Session => "session",
            Self::Unknown => "unknown",
        }
    }
}

/// What a process reaches of macOS's services through its bootstrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MacosServices {
    pub(crate) context: MacosServiceContext,
    /// Whether the libinfo service behind user, host and process lookups
    /// answers. False once the process's login session is gone.
    pub(crate) reachable: bool,
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn macos_services() -> Option<MacosServices> {
    None
}

/// Best-effort short host name of the machine running this process, e.g.
/// `host-b` for a host reported as `host-b.local`. Returns `None` when the OS
/// lookup fails or yields an empty name. The short form drops everything from
/// the first `.` so an FQDN or `.local` suffix never leaks into the UI. Casing
/// is preserved; callers style it to taste.
///
/// Reads the raw name through the platform `hostname()` above, so there is one
/// OS lookup per target and this layer only owns the truncation policy.
pub fn short_hostname() -> Option<String> {
    short_host_label(&hostname()?)
}

/// Reduce a raw host name to its short display label: the segment before the
/// first `.`, trimmed. Returns `None` when nothing usable is left. Kept pure
/// and separate from the OS read so the truncation policy is unit-testable.
fn short_host_label(raw: &str) -> Option<String> {
    let short = raw.split('.').next().unwrap_or(raw).trim();
    (!short.is_empty()).then(|| short.to_string())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn detach_server_daemon_command(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    #[cfg(target_os = "macos")]
    macos::configure_server_daemon_context(command);

    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Starts a live handoff's replacement server, detached like any server
/// daemon, and returns its pid, or 0 when launchd started it.
///
/// On macOS the replacement goes through the same one-shot launchd job as a
/// client-started server, so it gets a resource coalition of its own instead
/// of the one every earlier server in its handoff chain was born into, which
/// on macOS can be shared with the user's launch agents
/// (fork issue 288).
/// The fallback replacement is still responsible for itself, so privacy
/// prompts from its panes name its own binary rather than the server it
/// replaces (fork issue 240).
///
/// `user_context_requested` is the handoff's caller asking the replacement
/// to take the per-user macOS context (fork issue 226); a replacement that
/// will hold it leaves the SSH login of its source behind (fork issue 319).
#[cfg(unix)]
pub(crate) fn spawn_handoff_server(
    command: &mut std::process::Command,
    user_context_requested: bool,
) -> std::io::Result<u32> {
    #[cfg(not(target_os = "macos"))]
    let _ = user_context_requested;
    #[cfg(target_os = "macos")]
    {
        macos::leave_ssh_login_for_user_context(
            command,
            user_context_requested || macos::holds_user_context(),
        );
        // Behind `[experimental] pane_jobs` with the pane jobs it belongs to
        // (fork issue 288): alone it moves the server, not the panes.
        if macos::pane_job::enabled() {
            macos::keep_server_context_through_launchd(command);
            match macos::spawn_launchd_job(command) {
                Ok(_label) => return Ok(0),
                Err(err) => {
                    tracing::info!(%err, "starting the handoff server directly instead of through launchd");
                }
            }
        }
        macos::configure_server_daemon_context(command);
        match macos::spawn_disclaimed_daemon(command) {
            Ok(pid) => return Ok(pid),
            Err(err) => {
                tracing::info!(%err, "spawning the handoff server without its own responsibility");
            }
        }
    }
    detach_server_daemon_command(command);
    command.spawn().map(|child| child.id())
}

/// A pane program's keeper job on macOS (fork issue 288), carried across a
/// live handoff so the replacement server hears the program's exit.
#[cfg(unix)]
// Only macOS builds one; other Unix servers only carry it in handoff state.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PaneJobLink {
    pub label: String,
    pub token: String,
}

/// Starts a pane program outside the server, on the PTY whose slave is `tty`:
/// on macOS under its own launchd job when `[experimental] pane_jobs` is on
/// (fork issue 288), else
/// through the pane anchor, so its privacy answers outlive server upgrades
/// (fork issue 246).
/// `None` means the caller spawns it itself.
#[cfg(target_os = "macos")]
pub(crate) fn spawn_pane_program(
    command: &portable_pty::CommandBuilder,
    tty: &std::path::Path,
) -> Option<std::io::Result<Box<dyn portable_pty::Child + Send + Sync>>> {
    macos::pane_job::spawn(command, tty).or_else(|| macos::pane_anchor::spawn(command, tty))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn spawn_pane_program(
    _command: &portable_pty::CommandBuilder,
    _tty: &std::path::Path,
) -> Option<std::io::Result<Box<dyn portable_pty::Child + Send + Sync>>> {
    None
}

/// Why panes start without their own launchd job although `[experimental]
/// pane_jobs` is on; given once per server, for its one notice.
pub(crate) fn take_pane_jobs_unavailable() -> Option<String> {
    #[cfg(target_os = "macos")]
    return macos::pane_job::take_fallback_notice();
    #[cfg(not(target_os = "macos"))]
    None
}

/// `[experimental] pane_jobs`: start new macOS panes under launchd jobs.
pub(crate) fn set_pane_jobs(enabled: bool) {
    #[cfg(target_os = "macos")]
    macos::pane_job::set_enabled(enabled);
    #[cfg(not(target_os = "macos"))]
    if enabled {
        tracing::warn!("[experimental] pane_jobs is macOS only; panes start as before");
    }
}

/// Whether a pane suspended by the end of its pane job may start again now
/// (fork issue 288). Always, where panes have no jobs.
// Tests inject their own probe: the real one asks launchd.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn pane_jobs_ready_for_resume() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::pane_job::ready_for_resume()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// The keeper job of the running pane program `pid`, if it has one.
#[cfg(unix)]
pub(crate) fn pane_job_link(pid: u32) -> Option<PaneJobLink> {
    #[cfg(target_os = "macos")]
    {
        macos::pane_job::link(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}

/// How a handed-off job pane learns its program's exit: called once its
/// terminal closed, it waits up to the given time for the keeper's report.
#[cfg(unix)]
pub(crate) type AdoptedPaneExit =
    Box<dyn FnOnce(std::time::Duration) -> Option<portable_pty::ExitStatus> + Send>;

/// Takes over a job pane from the server this one replaces.
#[cfg(unix)]
pub(crate) fn adopt_pane_job(link: PaneJobLink, pid: u32) -> Option<AdoptedPaneExit> {
    #[cfg(target_os = "macos")]
    {
        macos::pane_job::adopt(link, pid).map(|wait| Box::new(wait) as AdoptedPaneExit)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (link, pid);
        None
    }
}

/// Connects to or starts the pane anchor off the app loop as the server starts.
#[cfg(target_os = "macos")]
pub(crate) fn start_pane_anchor_early() {
    macos::pane_anchor::start_early();
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn start_pane_anchor_early() {}

/// The server now serves clients: a pane spawn no longer waits for the anchor.
#[cfg(target_os = "macos")]
pub(crate) fn pane_anchor_serving() {
    macos::pane_anchor::serving();
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn pane_anchor_serving() {}

/// Runs the pane anchor or a pane keeper when this process was started as one.
#[cfg(target_os = "macos")]
pub(crate) fn maybe_run_pane_helper(args: &[String]) -> Option<std::io::Result<()>> {
    match args.get(1).map(String::as_str) {
        Some(macos::pane_anchor::SUBCOMMAND) => Some(macos::pane_anchor::run(&args[2..])),
        Some(macos::pane_job::SUBCOMMAND) => Some(macos::pane_job::run(&args[2..])),
        _ => None,
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn maybe_run_pane_helper(_args: &[String]) -> Option<std::io::Result<()>> {
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn current_process_is_detached_server_daemon() -> bool {
    unsafe { libc::getsid(0) == libc::getpid() }
}

/// Raised by the SIGCONT handler, consumed by the client.
#[cfg(unix)]
static TERMINAL_CONTINUE_SIGNALLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn record_terminal_continue_signal(_signal: libc::c_int) {
    TERMINAL_CONTINUE_SIGNALLED.store(true, std::sync::atomic::Ordering::Release);
}

/// Records SIGCONT, which says the process runs again after a stop.
#[cfg(unix)]
pub(crate) fn watch_terminal_continue_signal() {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction =
        record_terminal_continue_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    action.sa_flags = libc::SA_RESTART;
    unsafe {
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGCONT, &action, std::ptr::null_mut());
    }
}

/// Returns whether SIGCONT arrived since the last call.
#[cfg(unix)]
pub(crate) fn take_terminal_continue_signal() -> bool {
    TERMINAL_CONTINUE_SIGNALLED.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// Raised by the SIGWINCH handler, consumed by the host resize watcher.
#[cfg(unix)]
static TERMINAL_RESIZE_SIGNALLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn record_terminal_resize_signal(_signal: libc::c_int) {
    TERMINAL_RESIZE_SIGNALLED.store(true, std::sync::atomic::Ordering::Release);
}

/// Records SIGWINCH events that size polling can miss.
#[cfg(unix)]
pub(crate) fn watch_terminal_resize_signal() {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction =
        record_terminal_resize_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // Keep blocking stdin and socket reads from failing with EINTR.
    action.sa_flags = libc::SA_RESTART;
    unsafe {
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGWINCH, &action, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
pub(crate) fn watch_terminal_resize_signal() {}

/// Returns whether a terminal size change was signalled since the last call.
#[cfg(unix)]
pub(crate) fn take_terminal_resize_signal() -> bool {
    TERMINAL_RESIZE_SIGNALLED.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// Windows relies on size polling.
#[cfg(not(unix))]
pub(crate) fn take_terminal_resize_signal() -> bool {
    false
}

#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardCommand {
    pub program: &'static str,
    pub args: &'static [&'static str],
}

/// A picture read from this computer's clipboard. `read_clipboard_image` returns `Ok(None)` when
/// the clipboard has none, and `ErrorKind::FileTooLarge` for one over
/// `MAX_CLIPBOARD_IMAGE_PAYLOAD`, where the platform can tell the two apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImage {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LimitedRead {
    Empty,
    Complete(Vec<u8>),
    Oversized,
}

pub(crate) fn read_limited_reader(
    mut reader: impl std::io::Read,
    max_bytes: usize,
) -> std::io::Result<LimitedRead> {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8192];

    while bytes.len() < max_bytes {
        let remaining = max_bytes - bytes.len();
        let read_len = remaining.min(buffer.len());
        let bytes_read = match reader.read(&mut buffer[..read_len]) {
            Ok(bytes_read) => bytes_read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if bytes_read == 0 {
            return if bytes.is_empty() {
                Ok(LimitedRead::Empty)
            } else {
                Ok(LimitedRead::Complete(bytes))
            };
        }
        bytes.extend_from_slice(&buffer[..bytes_read]);
    }

    let mut sentinel = [0_u8; 1];
    loop {
        return match reader.read(&mut sentinel) {
            Ok(0) if bytes.is_empty() => Ok(LimitedRead::Empty),
            Ok(0) => Ok(LimitedRead::Complete(bytes)),
            Ok(_) => Ok(LimitedRead::Oversized),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => Err(err),
        };
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RemoteSshConfigPaths {
    pub(crate) user_config: Option<std::path::PathBuf>,
    pub(crate) system_config: Option<std::path::PathBuf>,
    pub(crate) multiplexing: bool,
}

pub(crate) const REMOTE_BRIDGE_IDLE_TIMEOUT_SUPPORTED: bool =
    cfg!(any(target_os = "linux", target_os = "macos"));

#[cfg(unix)]
mod remote_bridge;
#[cfg(all(test, unix))]
pub(crate) use remote_bridge::IDLE_TIMEOUT as REMOTE_BRIDGE_IDLE_TIMEOUT;
#[cfg(all(test, unix))]
mod remote_bridge_tests;
#[cfg(unix)]
mod unix_common;
/// Other Unix platforms keep their existing input admission policy.
/// Their _PC_MAX_CANON values need not describe the actual queue capacity.
#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Clone, Default)]
pub(crate) struct PtyInputGuard;

#[cfg(all(unix, not(target_os = "macos")))]
impl PtyInputGuard {
    pub(crate) fn new(_master: &std::sync::Arc<std::fs::File>) -> Self {
        Self
    }

    pub(crate) fn validate(&self, _bytes: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
}
#[cfg(unix)]
pub(crate) mod unix_image_files;
#[cfg(unix)]
pub(crate) use unix_common::{
    begin_cli_output, bind_owner_only, end_cli_output, forward_remote_bridge_stdio,
    ignore_server_hangup, isolate_background_command, kill_background_child, line_editor_active,
    local_stream_peer_description, local_stream_peer_pid, parent_pid, process_name,
    process_session, random_token, spawn_server_signal_monitor, unix_stream_peer_is,
    unix_stream_peer_pid, unix_stream_peer_uid, ChildPipe, ProcessIdentity, ProcessTerminal,
    RemoteBridgeWake,
};

/// A process in one of a pane's sessions and its parent (0 when unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionMember {
    pub pid: u32,
    pub parent: u32,
}

/// Every process in the sessions of `pids`, with its parent: what the idle
/// move reads to tell a pane's own processes from foreign ones
/// (core-phase3 D9). Where parents cannot be read, every parent is 0.
pub(crate) fn session_members(pids: &[u32]) -> Vec<SessionMember> {
    let mut members: Vec<u32> = pids
        .iter()
        .filter(|pid| **pid > 0)
        .flat_map(|pid| session_processes(*pid))
        .collect();
    members.sort_unstable();
    members.dedup();
    members
        .into_iter()
        .map(|pid| SessionMember {
            pid,
            parent: member_parent(pid),
        })
        .collect()
}

#[cfg(unix)]
fn member_parent(pid: u32) -> u32 {
    parent_pid(pid).unwrap_or(0)
}

#[cfg(not(unix))]
fn member_parent(_pid: u32) -> u32 {
    0
}

mod client_state;
pub(crate) use client_state::{
    create_private_state_file, publish_file, replace_file, sync_parent_directory,
};

#[cfg(not(unix))]
pub(crate) fn begin_cli_output() {}

#[cfg(not(unix))]
pub(crate) fn end_cli_output() {}

#[cfg(any(windows, test))]
mod session_ancestry;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(not(windows))]
pub(crate) use process_cwd as pane_process_cwd;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod fallback;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub use fallback::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn available_pane_shell_from_job(child_pid: u32, job: ForegroundJob) -> Option<String> {
    if job.process_group_id != child_pid
        || job.processes.iter().any(|process| process.pid != child_pid)
    {
        return None;
    }
    job.processes
        .into_iter()
        .find(|process| process.pid == child_pid)
        .map(|process| process.name)
        .filter(|name| is_pane_shell_process_name(name))
}

/// The pane's shell when it is waiting at its prompt, looking through a
/// recognised PTY wrapper to the shell it hosts.
///
/// A wrapper such as `atuin pty-proxy` replaces the pane's shell and re-runs it
/// inside a PTY of its own, so the pane's own foreground job is only ever the
/// wrapper. The wrapper stands in for the shell only when it is alone in that
/// job, and its shell counts only when that shell is itself alone at the front
/// of the nested PTY: a command or a subshell there means the pane is busy.
///
/// `nested` returns the wrapper's child that owns the nested PTY together with
/// that PTY's foreground job, so the job can be checked against the child.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn available_pane_shell_behind_wrapper(
    child_pid: u32,
    job: ForegroundJob,
    is_wrapper: impl Fn(&ForegroundProcess) -> bool,
    nested: impl FnOnce(u32) -> Option<(u32, ForegroundJob)>,
) -> Option<String> {
    if job.process_group_id != child_pid
        || job.processes.iter().any(|process| process.pid != child_pid)
    {
        return None;
    }
    let leader = job
        .processes
        .iter()
        .find(|process| process.pid == child_pid)?;
    if is_pane_shell_process_name(&leader.name) {
        return Some(leader.name.clone());
    }
    if !is_wrapper(leader) {
        return None;
    }
    let (shell_pid, nested_job) = nested(child_pid)?;
    available_pane_shell_from_job(shell_pid, nested_job)
}

/// Pick the child that owns a nested PTY and resolve its foreground job.
///
/// This is the shared half of `nested_foreground_job_with_owner`: "the foreground job of
/// the PTY this process owns". A process that replaces the pane's shell and
/// re-runs it inside a PTY of its own hides that shell's job from the pane's
/// own foreground scan, and this reaches across that boundary.
///
/// `children` yields each child of the process paired with the device id of its
/// controlling terminal, and `foreground_job` is the platform's ordinary
/// foreground-job lookup. Only a child holding a controlling terminal of its
/// own, different from the parent's, is followed: a child sharing the parent's
/// terminal is an ordinary child rather than a nested PTY, and following it
/// would make this a one-level process-tree walk instead.
#[cfg(any(target_os = "linux", target_os = "macos"))]
///
/// Returns the child that owns the nested PTY alongside its foreground job.
pub(crate) fn nested_foreground_job_from_children(
    parent_terminal: u64,
    children: impl IntoIterator<Item = (u32, Option<u64>)>,
    mut foreground_job: impl FnMut(u32) -> Option<ForegroundJob>,
) -> Option<(u32, ForegroundJob)> {
    children
        .into_iter()
        .filter(|(_, terminal)| terminal.is_some_and(|terminal| terminal != parent_terminal))
        .find_map(|(pid, _)| foreground_job(pid).map(|job| (pid, job)))
}

fn normalized_process_name(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim_start_matches('-')
        .trim_end_matches(".exe")
        .to_ascii_lowercase()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn is_powershell_process_name(name: &str) -> bool {
    matches!(
        normalized_process_name(name).as_str(),
        "pwsh" | "powershell"
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn interactive_unix_shell_command(
    argv: &[String],
    shell_name: &str,
    quote_posix_arg: fn(&str) -> String,
) -> Option<String> {
    let quote = if is_powershell_process_name(shell_name) {
        quote_powershell_arg
    } else {
        quote_posix_arg
    };
    let mut parts = argv.iter();
    let mut command = quote(parts.next()?);
    for part in parts {
        command.push(' ');
        command.push_str(&quote(part));
    }
    Some(command)
}

pub(crate) fn quote_powershell_arg(value: &str) -> String {
    if !value.is_empty()
        && !value.starts_with('-')
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'_' | b'-' | b'.' | b'/' | b':' | b'+' | b'=')
        })
    {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "''"))
}

pub(crate) fn quote_windows_command_line_arg(value: &str) -> String {
    if !value.is_empty()
        && !value
            .chars()
            .any(|ch| matches!(ch, ' ' | '\t' | '\n' | '\x0b' | '"'))
    {
        return value.to_string();
    }

    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for ch in value.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        if ch == '"' {
            quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
        } else {
            quoted.push_str(&"\\".repeat(backslashes));
        }
        backslashes = 0;
        quoted.push(ch);
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

pub(crate) fn is_pane_shell_process_name(name: &str) -> bool {
    let normalized = normalized_process_name(name);
    matches!(
        normalized.as_str(),
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "fish"
            | "ksh"
            | "mksh"
            | "csh"
            | "tcsh"
            | "elvish"
            | "xonsh"
            | "nu"
            | "pwsh"
            | "powershell"
            | "cmd"
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn process_agent_hint(_pid: u32) -> Option<crate::detect::Agent> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn process_env_var(_pid: u32, _name: &str) -> Option<String> {
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn parse_agent_env_hint(environ: &[u8]) -> Option<crate::detect::Agent> {
    for record in environ.split(|&byte| byte == 0) {
        let Some(value) = record.strip_prefix(b"HERDR_AGENT=") else {
            continue;
        };
        return crate::detect::parse_agent_label(std::str::from_utf8(value).ok()?);
    }
    None
}

/// The value of `name` in a NUL-separated environment block.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn env_block_value(environ: &[u8], name: &str) -> Option<String> {
    environ.split(|&byte| byte == 0).find_map(|record| {
        let value = record.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
        String::from_utf8(value.to_vec()).ok()
    })
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[derive(Debug)]
pub(crate) struct InputSourceRestore;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn switch_to_ascii_input_source() -> Option<InputSourceRestore> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn pump_input_source_runloop() {}

/// Switches the host keyboard input source while prefix mode is active.
///
/// `App` drives this through a trait so the prefix-mode transitions can be
/// tested with a fake, without touching the real macOS APIs or leaking a
/// platform-specific restore type into `App`.
pub(crate) trait PrefixInputSource {
    /// Switch to an ASCII-capable input source for prefix commands. No-op if
    /// the current source is already ASCII-capable, the platform is
    /// unsupported, or the switch fails. Calling it again before `restore`
    /// keeps the source saved by the first call.
    fn switch_to_ascii(&mut self);

    /// Restore whatever `switch_to_ascii` saved. No-op if nothing was switched.
    fn restore(&mut self);
}

/// Production [`PrefixInputSource`] backed by the per-platform API.
#[derive(Default)]
pub(crate) struct RealPrefixInputSource {
    restore: Option<InputSourceRestore>,
}

impl PrefixInputSource for RealPrefixInputSource {
    fn switch_to_ascii(&mut self) {
        if self.restore.is_none() {
            // Drain pending input-source-change notifications so the read below is fresh (see
            // `pump_input_source_runloop`); a no-op on non-macOS.
            pump_input_source_runloop();
            self.restore = switch_to_ascii_input_source();
        }
    }

    fn restore(&mut self) {
        let _ = self.restore.take();
    }
}

#[cfg(all(test, any(unix, windows)))]
#[test]
fn child_exit_classification_only_checkpoints_interruptions() {
    for code in [0, 1, 130, 255, 0xC0000005] {
        let reason = classify_child_exit(&portable_pty::ExitStatus::with_exit_code(code));
        assert_eq!(reason, ChildExitReason::Exited, "exit code {code:#x}");
        assert!(!reason.requires_session_checkpoint());
    }
    #[cfg(windows)]
    let status = portable_pty::ExitStatus::with_exit_code(0xC000013A);
    #[cfg(not(windows))]
    let status = portable_pty::ExitStatus::with_signal("Terminated: 15");
    assert_eq!(classify_child_exit(&status), ChildExitReason::Interrupted);
    assert!(classify_child_exit(&status).requires_session_checkpoint());
    #[cfg(unix)]
    assert!(ChildExitReason::Handoff.requires_session_checkpoint());
    assert!(!ChildExitReason::WaitFailed.requires_session_checkpoint());
    assert!(!classify_child_exit(&status).suspends_pane());
    #[cfg(unix)]
    for keeper_status in [unix_common::PANE_JOB_STOPPED, unix_common::PANE_KEEPER_LOST] {
        let reason = classify_child_exit(&portable_pty::ExitStatus::with_signal(keeper_status));
        assert_eq!(
            reason,
            ChildExitReason::Suspended(SuspendCause::PaneJobEnded),
            "{keeper_status}"
        );
        assert!(reason.suspends_pane());
        assert!(reason.requires_session_checkpoint());
    }
}

// Fork issue 409: a sweep's signal reaches a listed process only while its
// pid still has the start token recorded when it was listed.
#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
#[test]
fn a_listed_process_is_signalled_only_while_its_pid_has_its_start_token() {
    use std::time::{Duration, Instant};

    #[cfg(unix)]
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    #[cfg(windows)]
    let mut child = {
        let shell =
            std::env::var_os("ComSpec").unwrap_or_else(|| r"C:\Windows\System32\cmd.exe".into());
        std::process::Command::new(shell)
            .args(["/D", "/Q", "/C", "ping -n 11 127.0.0.1 > NUL"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn cmd")
    };
    let pid = child.id();
    let started = process_start_token(pid).expect("child start token");

    let stranger = ProgramIdentity {
        pid,
        started: started.wrapping_add(1),
    };
    signal_listed_process(stranger, Signal::Kill);
    std::thread::sleep(Duration::from_millis(200));
    let spared = child.try_wait().expect("child status").is_none();
    #[cfg(windows)]
    let listed_before_now = start_token_now().is_some_and(|now| started < now);

    signal_listed_process(ProgramIdentity { pid, started }, Signal::Kill);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ended = false;
    while Instant::now() < deadline {
        if child.try_wait().expect("child status").is_some() {
            ended = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();

    assert!(spared, "a pid without the listed start token was signalled");
    assert!(ended, "the listed process outlived its kill");
    #[cfg(windows)]
    assert!(
        listed_before_now,
        "a running process's creation time is not before now"
    );
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A server the client started stays the client's child (it only setsid()s), and after a live
    /// handoff the old server exits while the client lives on, so an unreaped child is a zombie until
    /// the client exits. fork issue 179
    /// On macOS this is the fallback when launchd cannot start the server (over SSH, for one).
    #[test]
    fn a_launched_server_daemon_is_reaped_when_it_exits() {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "exit 0"]);
        let pid = spawn_reaped_daemon(&mut command).expect("launch the stand-in daemon");

        // kill(pid, 0) succeeds for a zombie and fails with ESRCH once it is reaped.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let reaped = loop {
            let alive = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
            if !alive {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(reaped, "the exited daemon {pid} was left as a zombie");
    }

    /// Over SSH a handoff replacement stays our own detached child, so the
    /// handoff knows its pid and rollback can reap it.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_ssh_handoff_spawns_its_replacement_directly() {
        std::env::set_var("SSH_CONNECTION", "192.0.2.1 22 192.0.2.2 22");
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", "exit 0", "sh", "--handoff-import"]);
        let pid =
            spawn_handoff_server(&mut command, false).expect("spawn the stand-in replacement");
        std::env::remove_var("SSH_CONNECTION");

        assert_ne!(pid, 0, "not started through launchd");
        let mut status = 0;
        // SAFETY: waits on the child this test just spawned.
        let reaped = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) };
        assert_eq!(reaped, pid as libc::pid_t, "the replacement is our child");
    }

    // Security review M3 (Sol H6): only a missing process reads as gone.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_reaped_child_has_no_process_and_a_live_one_its_token() {
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn true");
        let pid = child.id();
        child.wait().expect("reap true");
        assert_eq!(process_start(pid), ProcessStart::NoSuchProcess);
        assert_eq!(
            process_start(std::process::id()).token(),
            process_start_token(std::process::id())
        );
        assert!(process_start(std::process::id()).token().is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn live_pane_process_group_rejects_processes_outside_the_pane_session() {
        use std::os::unix::process::CommandExt;

        let mut detached = std::process::Command::new("sleep");
        detached.arg("30");
        // SAFETY: setsid is async-signal-safe and touches only the child.
        unsafe {
            detached.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut detached = detached.spawn().expect("spawn detached");
        let token = process_start_token(detached.id()).expect("start token");
        let mut gone = std::process::Command::new("true").spawn().expect("spawn");
        let gone_pid = gone.id();
        gone.wait().expect("reap");

        assert_eq!(
            live_pane_process_group(std::process::id(), detached.id(), token),
            None,
            "a live process in another terminal session"
        );
        assert_eq!(
            live_pane_process_group(gone_pid, detached.id(), token),
            None,
            "a pane shell that is gone"
        );
        let _ = detached.kill();
        let _ = detached.wait();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn live_pane_process_group_follows_the_agent_process_not_its_job() {
        use std::os::unix::process::CommandExt;

        let shell_pid = std::process::id();
        let mut wrapper = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .expect("spawn wrapper");
        let job = wrapper.id();
        let mut agent = std::process::Command::new("sleep")
            .arg("30")
            .process_group(job as i32)
            .spawn()
            .expect("spawn agent");
        let agent_pid = agent.id();
        let token = process_start_token(agent_pid).expect("agent start token");
        let wrapper_token = process_start_token(job).expect("wrapper start token");

        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token),
            Some(job)
        );
        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token + 1),
            None,
            "a reused pid has a different start token"
        );
        unsafe {
            libc::kill(agent_pid as libc::pid_t, libc::SIGSTOP);
        }
        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token),
            Some(job)
        );

        unsafe {
            libc::kill(agent_pid as libc::pid_t, libc::SIGKILL);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while live_pane_process_group(shell_pid, agent_pid, token).is_some()
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token),
            None,
            "an unreaped agent must not count as alive while its wrapper lives"
        );
        assert_eq!(
            live_pane_process_group(shell_pid, job, wrapper_token),
            Some(job)
        );
        agent.wait().expect("reap agent");
        assert_eq!(live_pane_process_group(shell_pid, agent_pid, token), None);
        let _ = wrapper.kill();
        let _ = wrapper.wait();
    }

    #[test]
    fn terminal_resize_signal_is_recorded_once_per_delivery() {
        watch_terminal_resize_signal();
        assert!(!take_terminal_resize_signal());

        unsafe {
            libc::raise(libc::SIGWINCH);
        }

        assert!(take_terminal_resize_signal());
        assert!(!take_terminal_resize_signal());
    }

    #[test]
    fn pane_shell_process_names_reject_exec_replacement_programs() {
        for shell in ["bash", "-zsh", "/bin/fish", "pwsh", "powershell.exe"] {
            assert!(is_pane_shell_process_name(shell), "{shell}");
        }
        for program in ["vim", "nvim", "cargo", "test-runner", "opencode"] {
            assert!(!is_pane_shell_process_name(program), "{program}");
        }
    }

    #[test]
    fn short_host_label_strips_domain_and_trims() {
        assert_eq!(short_host_label("host-b.local").as_deref(), Some("host-b"));
        assert_eq!(
            short_host_label("host.sub.example.com").as_deref(),
            Some("host")
        );
        assert_eq!(short_host_label("  bare  ").as_deref(), Some("bare"));
        assert_eq!(short_host_label("plain").as_deref(), Some("plain"));
    }

    #[test]
    fn short_host_label_rejects_empty_or_leading_dot() {
        assert_eq!(short_host_label(""), None);
        assert_eq!(short_host_label("   "), None);
        assert_eq!(short_host_label(".local"), None);
    }

    #[test]
    fn hostname_returns_short_dotless_label() {
        // A real host always has a name; assert the label is short and clean.
        let host = short_hostname().expect("host name available");
        assert!(!host.is_empty());
        assert!(
            !host.contains('.'),
            "expected a short host label, got {host:?}"
        );
    }

    #[test]
    fn detached_custom_command_preserves_unix_login_shell_flag() {
        let cmd = detached_custom_command_process("echo hello");
        assert_eq!(cmd.get_program(), std::ffi::OsStr::new("/bin/sh"));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("-lc"),
                std::ffi::OsStr::new("echo hello")
            ]
        );
    }

    #[test]
    fn pane_custom_command_builder_preserves_unix_shell_flag() {
        let expected: Vec<std::ffi::OsString> =
            vec!["/bin/sh".into(), "-c".into(), "echo hello".into()];
        assert_eq!(
            pane_custom_command_pty_builder("echo hello").get_argv(),
            &expected
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn parse_agent_env_hint_accepts_known_agents() {
        assert_eq!(
            parse_agent_env_hint(b"PATH=/bin\0HERDR_AGENT=claude\0TERM=xterm\0"),
            Some(crate::detect::Agent::Claude)
        );
        assert_eq!(
            parse_agent_env_hint(b"HERDR_AGENT=codex"),
            Some(crate::detect::Agent::Codex)
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn env_block_value_reads_one_exact_name() {
        let environ = b"CLAUDE_CONFIG_DIR_X=/no\0CLAUDE_CONFIG_DIR=/a/b\0TERM=xterm\0";
        assert_eq!(
            env_block_value(environ, "CLAUDE_CONFIG_DIR").as_deref(),
            Some("/a/b")
        );
        assert_eq!(env_block_value(environ, "CLAUDE"), None);
        assert_eq!(env_block_value(b"PATH=/bin", "CLAUDE_CONFIG_DIR"), None);
    }

    /// A process to read: this test binary, waiting. Not `/bin/sleep`: macOS
    /// hides the environment of its own platform binaries.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    #[ignore = "started by process_env_var_reads_a_running_process"]
    fn process_env_var_target_waits() {
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    /// Fork issue 248: the value a running process was started with.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn process_env_var_reads_a_running_process() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::tests::process_env_var_target_waits",
                "--ignored",
            ])
            .env("HERDR_TEST_248", "/tmp/claude-b")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut value = None;
        for _ in 0..50 {
            value = process_env_var(child.id(), "HERDR_TEST_248");
            if value.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let missing = process_env_var(child.id(), "HERDR_TEST_248_NOT_SET");
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(value.as_deref(), Some("/tmp/claude-b"));
        assert_eq!(missing, None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn parse_agent_env_hint_ignores_missing_or_unknown_agents() {
        assert_eq!(parse_agent_env_hint(b"PATH=/bin\0TERM=xterm\0"), None);
        assert_eq!(parse_agent_env_hint(b"HERDR_AGENT=not-an-agent\0"), None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn interactive_shell_command_quotes_for_posix_and_powershell() {
        let argv = vec![
            "pi".into(),
            String::new(),
            "two words".into(),
            "a'b".into(),
            "$HOME".into(),
            "semi;colon".into(),
            "@options".into(),
        ];
        assert_eq!(
            interactive_shell_command(&argv, "bash").as_deref(),
            Some("pi '' 'two words' 'a'\\''b' '$HOME' 'semi;colon' @options")
        );
        assert_eq!(
            interactive_shell_command(&argv, "pwsh").as_deref(),
            Some("pi '' 'two words' 'a''b' '$HOME' 'semi;colon' '@options'")
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn test_job(process_group_id: u32) -> ForegroundJob {
        ForegroundJob {
            process_group_id,
            processes: vec![ForegroundProcess {
                pid: process_group_id,
                name: "claude".into(),
                argv0: None,
                argv: None,
                cmdline: None,
            }],
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn process_start_time_is_a_recent_past_instant() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_millis() as i64;
        let started = process_started_at_ms(std::process::id()).expect("own start time");
        assert!(started <= now, "started {started} after now {now}");
        assert!(
            now - started < 24 * 60 * 60 * 1000,
            "started {started}, now {now}"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn lone_job(pid: u32, name: &str) -> ForegroundJob {
        ForegroundJob {
            process_group_id: pid,
            processes: vec![ForegroundProcess {
                pid,
                name: name.into(),
                argv0: None,
                argv: None,
                cmdline: None,
            }],
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn is_test_wrapper(process: &ForegroundProcess) -> bool {
        process.name == "atuin"
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn available_shell_accepts_the_pane_shell_at_its_prompt() {
        assert_eq!(
            available_pane_shell_behind_wrapper(
                10,
                lone_job(10, "zsh"),
                is_test_wrapper,
                |_| panic!("a bare shell needs no nested lookup"),
            )
            .as_deref(),
            Some("zsh")
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn available_shell_looks_through_a_wrapper_to_its_shell_at_the_prompt() {
        assert_eq!(
            available_pane_shell_behind_wrapper(
                10,
                lone_job(10, "atuin"),
                is_test_wrapper,
                |pid| (pid == 10).then(|| (20, lone_job(20, "zsh"))),
            )
            .as_deref(),
            Some("zsh")
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn available_shell_refuses_a_wrapped_shell_running_a_command() {
        assert_eq!(
            available_pane_shell_behind_wrapper(10, lone_job(10, "atuin"), is_test_wrapper, |_| {
                Some((20, lone_job(30, "vim")))
            },),
            None
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn available_shell_refuses_a_nested_shell_that_is_not_the_wrappers_own() {
        // A subshell started from the wrapped shell leads the nested terminal's
        // foreground job, but it is not the shell the wrapper hosts.
        assert_eq!(
            available_pane_shell_behind_wrapper(10, lone_job(10, "atuin"), is_test_wrapper, |_| {
                Some((20, lone_job(30, "bash")))
            },),
            None
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn available_shell_refuses_a_wrapper_without_a_nested_terminal() {
        assert_eq!(
            available_pane_shell_behind_wrapper(10, lone_job(10, "atuin"), is_test_wrapper, |_| {
                None
            }),
            None
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn available_shell_does_not_look_behind_an_unrecognised_program() {
        assert_eq!(
            available_pane_shell_behind_wrapper(
                10,
                lone_job(10, "vim"),
                is_test_wrapper,
                |_| panic!("only a recognised wrapper is looked behind"),
            ),
            None
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn available_shell_refuses_a_wrapper_sharing_its_job_with_another_process() {
        let mut job = lone_job(10, "atuin");
        job.processes.push(ForegroundProcess {
            pid: 11,
            name: "sleep".into(),
            argv0: None,
            argv: None,
            cmdline: None,
        });
        assert_eq!(
            available_pane_shell_behind_wrapper(10, job, is_test_wrapper, |_| {
                Some((20, lone_job(20, "zsh")))
            }),
            None
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn nested_lookup_follows_a_child_on_its_own_controlling_terminal() {
        assert_eq!(
            nested_foreground_job_from_children(5, [(200, Some(6))], |pid| Some(test_job(pid))),
            Some((200, test_job(200)))
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn nested_lookup_ignores_a_child_sharing_the_parent_controlling_terminal() {
        assert_eq!(
            nested_foreground_job_from_children(5, [(200, Some(5))], |pid| Some(test_job(pid))),
            None
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn nested_lookup_ignores_a_child_with_no_controlling_terminal() {
        assert_eq!(
            nested_foreground_job_from_children(5, [(200, None)], |pid| Some(test_job(pid))),
            None
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn nested_lookup_without_children_yields_nothing() {
        assert_eq!(
            nested_foreground_job_from_children(5, [], |pid| Some(test_job(pid))),
            None
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn nested_lookup_skips_ordinary_children_to_reach_the_nested_pty() {
        // Order matters: the ordinary child comes first and must not shadow the
        // nested one behind it.
        assert_eq!(
            nested_foreground_job_from_children(
                5,
                [(200, Some(5)), (300, None), (400, Some(6))],
                |pid| Some(test_job(pid))
            ),
            Some((400, test_job(400)))
        );
    }

    #[test]
    fn read_limited_reader_returns_complete_data_under_limit() {
        let input = std::io::Cursor::new(b"image".to_vec());
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Complete(b"image".to_vec())
        );
    }

    #[test]
    fn read_limited_reader_returns_empty_for_empty_input() {
        let input = std::io::Cursor::new(Vec::<u8>::new());
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Empty
        );
    }

    #[test]
    fn read_limited_reader_accepts_data_exactly_at_limit() {
        let input = std::io::Cursor::new(b"four".to_vec());
        assert_eq!(
            read_limited_reader(input, 4).expect("limited read"),
            LimitedRead::Complete(b"four".to_vec())
        );
    }

    #[test]
    fn read_limited_reader_rejects_data_over_limit() {
        let input = std::io::Cursor::new(b"oversized".to_vec());
        assert_eq!(
            read_limited_reader(input, 4).expect("limited read"),
            LimitedRead::Oversized
        );
    }

    #[test]
    fn read_limited_reader_retries_interrupted_reads() {
        struct InterruptedOnce {
            interrupted: bool,
            inner: std::io::Cursor<Vec<u8>>,
        }

        impl std::io::Read for InterruptedOnce {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                self.inner.read(buffer)
            }
        }

        let input = InterruptedOnce {
            interrupted: false,
            inner: std::io::Cursor::new(b"image".to_vec()),
        };
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Complete(b"image".to_vec())
        );
    }
}

#[cfg(not(unix))]
pub(crate) fn shared_ssh_control_path(
    _namespace: &std::path::Path,
    _target: &str,
) -> std::io::Result<std::path::PathBuf> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "interactive SSH recovery requires Unix OpenSSH multiplexing",
    ))
}
