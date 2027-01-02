use std::io;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering},
    Arc, Mutex, OnceLock,
};

use bytes::Bytes;
use portable_pty::CommandBuilder;
#[cfg(all(test, unix))]
use portable_pty::{native_pty_system, PtySize};
use ratatui::{layout::Rect, Frame};
#[cfg(test)]
use tokio::sync::watch;
use tokio::sync::{mpsc, Notify};
#[cfg(not(windows))]
use tracing::debug;
use tracing::{error, info, warn};

use crate::detect::{Agent, AgentState};
use crate::events::AppEvent;
use crate::layout::PaneId;
use crate::render_signal::RenderSignal;
pub(crate) use input_activity::InputActivity;
pub use input_activity::InputSource;
#[cfg(unix)]
pub(crate) use runtime_io::core_machines;
pub(crate) use runtime_io::core_session_name;
#[cfg(all(test, unix))]
pub(crate) use runtime_io::core_start_hooks;
pub(crate) use runtime_io::set_preferred_runtime;
#[cfg(unix)]
pub(crate) use runtime_io::waited_core_session_answers;
pub(crate) use runtime_io::CoreProgramRun;
pub(crate) use runtime_io::CoreRunCheck;
pub(crate) use runtime_io::CoreTerminalLink;
pub(crate) use runtime_io::GuardedEndRefusal;
use runtime_io::PaneIo;
use runtime_io::PtyReadResult;
pub(crate) use runtime_io::PtyReason;
pub(crate) use runtime_io::UnconfirmedKill;
#[cfg(unix)]
pub(crate) use runtime_io::{
    core_attach_failure, find_pane_core_terminals, CoreAttachFailure, PaneCoreSearch,
};
pub(crate) use runtime_io::{
    core_gave_up, core_session_answers, herdr_session_label, note_core_loss, orphan_core_terminals,
    primary_core_answers, reset_core_loss_guard, set_core_events, set_core_pty_panes, stable_name,
    starts_on_core, unclaimed_core_terminals, RuntimeChoice, UnclaimedCoreTerminal,
    UnendedCoreProgram,
};
#[cfg(unix)]
pub(crate) use runtime_io::{end_orphan_core_terminal, orphan_core_link};
#[cfg(not(test))]
pub(crate) use runtime_io::{publish_core_extras, publish_core_spaces};
#[cfg(unix)]
pub(crate) use runtime_io::{set_core_label_sync, write_core_label};
#[cfg(unix)]
pub(crate) use runtime_io::{view_connector, view_link, CoreConnector};
#[cfg(unix)]
pub(crate) use runtime_io::{
    CoreAddress, CoreFact, CoreSize, CoreViewerFact, CoreViewerInput, LabelWrite, Observed,
    ViewerDraft,
};
pub(crate) use runtime_io::{CoreStatusApp, CoreStatusRecord, CoreStatusWord};
#[cfg(all(test, unix))]
pub(crate) use runtime_io::{FakeConfig, FakeCore, FAKE_CORE_PID};

mod agent_detection;
mod background_agent;
mod cursor;
mod input;
mod input_activity;
mod kitty_keyboard;
mod osc;
mod runtime_io;
pub(crate) use runtime_io::{SubmitGate, SUBMIT_GATE_REFUSED};
mod state;
mod terminal;
mod xtgettcap;

// Pins the PTY-backed runtime before the backend seam (openspec/changes/runtime-seam).
#[cfg(all(test, unix))]
mod runtime_characterization_tests;
// Live checks of the herdr-core backend (openspec/changes/core-backend).
#[cfg(all(test, unix))]
mod core_backend_live_tests;

use self::agent_detection::{
    codex_prompt_ready, decide_detection_screen_read, decide_screen_detection_publish,
    detection_update_for_publish_with_osc, mark_detection_content_changed,
    observe_detection_content_change, DetectionPublishDecision, DetectionScreenReadDecision,
    DetectionScreenReadInput, DetectionTextCache, PendingIdleConfirmation,
    ScreenDetectionPublishInput, AGENT_PENDING_IDLE_RECHECK, AGENT_STARTUP_GRACE_WINDOW,
};
#[cfg(unix)]
#[cfg(unix)]
use self::agent_detection::{should_hold_seeded_detection, BasicDetectionSeedInit};
use self::background_agent::{AgentJobStatus, AgentJobTracker};
#[cfg(test)]
pub(crate) use self::terminal::test_encode_key_for_app;
#[cfg(unix)]
pub use self::terminal::InputState;
#[cfg(test)]
pub(crate) use self::terminal::SYNC_HOLD_MAX;
pub(crate) use self::terminal::{
    DetectedVerdict, TerminalCompressionStep, TerminalDirtyPatch, TerminalDirtyPatchOutcome,
    TerminalReadSnapshot, TerminalSearchDirection, TerminalSearchWindow, TerminalTextPoint,
    TerminalWordMotion,
};
use self::terminal::{GhosttyPaneTerminal, PaneTerminal};
pub use self::{
    state::PaneState,
    terminal::{ScrollMetrics, TerminalCursorState},
};

#[cfg(unix)]
pub(crate) use self::terminal::ProgramStatusReport;

pub(crate) struct TerminalDirtyPatchSnapshot {
    pub patch: TerminalDirtyPatchOutcome,
    pub content_revision: u64,
    pub scroll_metrics: Option<ScrollMetrics>,
    pub mouse_reporting: bool,
    pub sgr_pixel_mouse: bool,
    pub alternate_screen_active: bool,
    pub graphics_may_have_placements: bool,
}

const RELEASE_REACQUIRE_SUPPRESSION: std::time::Duration = std::time::Duration::from_secs(1);
const TERMINAL_COMPRESSION_IDLE: std::time::Duration = std::time::Duration::from_millis(250);
const TERMINAL_COMPRESSION_STEP: std::time::Duration = std::time::Duration::from_millis(1);
pub(crate) const PANE_TERM: &str = crate::ghostty::TERM;
/// Smallest terminal grid a pane is resized to.
pub(crate) const MIN_PANE_ROWS: u16 = 2;
pub(crate) const MIN_PANE_COLS: u16 = 4;
const PANE_COLORTERM: &str = "truecolor";
const FISH_HANDLE_REFLOW_ENV_VAR: &str = "fish_handle_reflow";

fn terminal_compression_permits() -> Arc<tokio::sync::Semaphore> {
    static PERMITS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    PERMITS
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4)))
        .clone()
}

fn spawn_blocking_with_compression_permit<T, F>(
    permit: tokio::sync::OwnedSemaphorePermit,
    operation: F,
) -> tokio::task::JoinHandle<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
}

fn apply_pane_terminal_env(cmd: &mut CommandBuilder) {
    // Each pane is rendered by herdr's own terminal layer, not the outer terminal
    // that launched the app. Advertising the inherited TERM leaks the host terminal
    // identity into shells and across SSH, which breaks redraw and cursor movement
    // when the remote side lacks matching terminfo entries.
    cmd.env("TERM", PANE_TERM);
    cmd.env("COLORTERM", PANE_COLORTERM);
    cmd.env("TERM_PROGRAM", "herdr");
    cmd.env("TERM_PROGRAM_VERSION", crate::build_info::version());
    // fish only skips its own resize repaint for terminals it recognizes as
    // reflowing. Herdr reflows too, and the competing repaint glues prompt copies.
    // Match the exact casing: Windows env keys are case-insensitive here, but
    // MSYS/Cygwin fish only reads the lowercase name.
    if !cmd
        .iter_full_env_as_str()
        .any(|(key, _)| key == FISH_HANDLE_REFLOW_ENV_VAR)
    {
        cmd.env(FISH_HANDLE_REFLOW_ENV_VAR, "0");
    }
    // Host handles refer to the outer terminal, never to this pane.
    for key in HOST_TERMINAL_HANDLE_ENV_VARS {
        cmd.env_remove(key);
    }
}

/// Host handles that name the outer terminal or multiplexer, never this pane.
const HOST_TERMINAL_HANDLE_ENV_VARS: [&str; 12] = [
    "ITERM_SESSION_ID",
    "LC_TERMINAL",
    "LC_TERMINAL_VERSION",
    "WEZTERM_PANE",
    "KITTY_WINDOW_ID",
    "WT_SESSION",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "ZELLIJ",
    "ZELLIJ_SESSION_NAME",
    "ZELLIJ_PANE_ID",
];

/// Identity of an agent session the server was started from. A new pane is not
/// its child; explicit launch env can opt back in.
const OUTER_AGENT_ENV_VARS: [&str; 6] = [
    "CODEX_THREAD_ID",
    "OMPCODE",
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PaneLaunchEnv {
    extra: Vec<(String, String)>,
    identity: PaneLaunchIdentity,
    /// The core machine the pane runs on, instead of this Mac
    /// (core-phase5 D5).
    #[cfg(unix)]
    on: Option<MachineTarget>,
}

/// What a request adds to a new pane's launch: its variables and, on Unix,
/// the core machine it runs on (core-phase5 D5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LaunchExtra {
    pub env: Vec<(String, String)>,
    #[cfg(unix)]
    pub on: Option<MachineTarget>,
}

impl From<Vec<(String, String)>> for LaunchExtra {
    fn from(env: Vec<(String, String)>) -> Self {
        // A literal per target: Windows has no `on`, and a rest pattern
        // there is a needless update under `-D warnings`.
        #[cfg(unix)]
        {
            Self { env, on: None }
        }
        #[cfg(not(unix))]
        {
            Self { env }
        }
    }
}

impl LaunchExtra {
    pub(crate) fn is_empty(&self) -> bool {
        #[cfg(unix)]
        if self.on.is_some() {
            return false;
        }
        self.env.is_empty()
    }
}

/// A core machine a new pane runs on, and the folder there the request
/// named (none of this Mac's folders goes; core-phase5 D5).
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MachineTarget {
    pub machine: crate::core_machine::MachineName,
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum PaneLaunchIdentity {
    #[default]
    Inherit,
    Managed {
        workspace_id: String,
        tab_id: String,
        pane_id: String,
    },
    OmitPane,
}

impl PaneLaunchEnv {
    pub(crate) fn from_extra(extra: impl Into<LaunchExtra>) -> Self {
        let extra = extra.into();
        Self {
            extra: extra.env,
            identity: PaneLaunchIdentity::Inherit,
            #[cfg(unix)]
            on: extra.on,
        }
    }

    /// The spawn of `program` on the pane's machine, when it has one.
    #[cfg(unix)]
    fn machine_spawn(
        &self,
        program: runtime_io::MachineProgram,
    ) -> Option<runtime_io::MachineSpawn> {
        self.on.as_ref().map(|target| runtime_io::MachineSpawn {
            machine: target.machine.clone(),
            program,
            cwd: target.cwd.clone(),
            env: self.extra.clone(),
        })
    }

    pub(crate) fn with_identity(
        mut self,
        workspace_id: String,
        tab_id: String,
        pane_id: String,
    ) -> Self {
        self.identity = PaneLaunchIdentity::Managed {
            workspace_id,
            tab_id,
            pane_id,
        };
        self
    }

    pub(crate) fn without_pane_identity(mut self) -> Self {
        self.identity = PaneLaunchIdentity::OmitPane;
        self
    }
}

/// Connection vars describing the ssh session a herdr process was launched from.
///
/// The server outlives that session: it daemonizes, keeps running after the ssh
/// connection closes, and survives handoffs, so by the time a pane spawns these
/// usually describe a connection that no longer exists. They never described the
/// pane's own client either, since any number of local or remote clients may be
/// attached. A pane that inherits them looks remote to every prompt, shell rc,
/// and tool that branches on ssh. Absent is more accurate than stale.
const STALE_SSH_CONNECTION_ENV_VARS: [&str; 3] = ["SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY"];

/// Atuin's PTY proxy marks the shell it wrapped, so a shell that re-runs its rc
/// inside the proxy does not wrap itself again.
///
/// Same staleness as the ssh vars above: the value describes a proxy between
/// some *other* shell and its terminal, not one between this pane's shell and
/// this pane's PTY. A pane that inherits it skips wrapping, and Atuin's OSC 133
/// output capture silently stops working there — the failure reports nothing,
/// it just never records. Clearing them lets each pane's shell decide for
/// itself, which is what Atuin already does per tmux pane.
const STALE_PTY_PROXY_ENV_VARS: [&str; 2] = ["ATUIN_PTY_PROXY_ACTIVE", "ATUIN_PTY_PROXY_TMUX"];

fn apply_pane_launch_env(cmd: &mut CommandBuilder, launch_env: &PaneLaunchEnv) {
    #[cfg(unix)]
    crate::platform::ssh_agent::apply_pane_env(cmd);
    // A new pane is not a child agent of the process that started the server.
    // Explicit launch env below can opt back into an intentional child session.
    for key in OUTER_AGENT_ENV_VARS {
        cmd.env_remove(key);
    }
    for var in STALE_SSH_CONNECTION_ENV_VARS {
        cmd.env_remove(var);
    }
    for var in STALE_PTY_PROXY_ENV_VARS {
        cmd.env_remove(var);
    }
    for (key, value) in &launch_env.extra {
        cmd.env(key, value);
    }
    cmd.env(crate::HERDR_ENV_VAR, crate::HERDR_ENV_VALUE);
    crate::integration::apply_pane_base_env(cmd);
    crate::platform::apply_pane_runtime_marker(cmd);
    match &launch_env.identity {
        PaneLaunchIdentity::Inherit => {}
        PaneLaunchIdentity::Managed {
            workspace_id,
            tab_id,
            pane_id,
        } => {
            cmd.env(crate::integration::HERDR_WORKSPACE_ID_ENV_VAR, workspace_id);
            cmd.env(crate::integration::HERDR_TAB_ID_ENV_VAR, tab_id);
            cmd.env(crate::integration::HERDR_PANE_ID_ENV_VAR, pane_id);
        }
        PaneLaunchIdentity::OmitPane => {
            cmd.env_remove(crate::integration::HERDR_PANE_ID_ENV_VAR);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PendingAgentRelease {
    agent: Agent,
    until: std::time::Instant,
}

/// What a new pane runtime shows: a program it starts, or one an earlier
/// server left running in herdr-core (core-backend D10).
enum PaneLaunch {
    Command {
        cmd: CommandBuilder,
        spawn_error_message: &'static str,
        /// Which backend the program starts on (core-phase3 D13).
        runtime: RuntimeChoice,
        /// The core machine it starts on instead (core-phase5 D5).
        #[cfg(unix)]
        machine: Option<runtime_io::MachineSpawn>,
    },
    #[cfg(unix)]
    ReattachCore {
        link: CoreTerminalLink,
        /// The pane's public id, which the terminal's labels must name.
        public_pane_id: Option<String>,
    },
    /// A view server's pane on a far terminal (core-phase5 D6).
    #[cfg(unix)]
    ViewCore { address: String },
}

impl PaneLaunch {
    /// Whether all of the pane's output comes from another host: a program
    /// on a core machine (core-phase5 D5, security review M1). Such output
    /// gets inline graphics only, no clipboard writes, and its reported
    /// folder is the far host's, never this Mac's.
    fn far_output(&self) -> bool {
        #[cfg(unix)]
        {
            match self {
                PaneLaunch::Command { machine, .. } => machine.is_some(),
                PaneLaunch::ReattachCore { link, .. } => link.machine().is_some(),
                // A view's pane shows a far herdr's terminal, its replayed
                // history included: all of it is far data (core-phase5 D6).
                PaneLaunch::ViewCore { .. } => true,
            }
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// The folder on the far host the program runs in, as the request or
    /// the saved link named it: far metadata for the save, never this
    /// Mac's cwd.
    fn far_cwd(&self) -> Option<std::path::PathBuf> {
        #[cfg(unix)]
        {
            match self {
                PaneLaunch::Command { machine, .. } => machine
                    .as_ref()
                    .and_then(|machine| machine.cwd.as_ref())
                    .map(std::path::PathBuf::from),
                PaneLaunch::ReattachCore { link, .. } => link.machine_cwd.clone(),
                // The far herdr saves its own pane's folder; a view saves none.
                PaneLaunch::ViewCore { .. } => None,
            }
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

#[derive(Clone, Copy, Default)]
struct SpawnInitialState<'a> {
    detected_agent: Option<Agent>,
    history_ansi: Option<&'a str>,
    windows_powershell_prompt_cwd_reporting: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AgentDetection {
    Enabled,
    Disabled,
}

/// A managed `agent start` settles for a few seconds before it may report ready. An agent identified
/// in that window is probed at the fast acquisition cadence, because a process that swaps itself in
/// place (a script that execs the real agent keeps its pid and group) is otherwise only seen again
/// after `PROCESS_RECHECK_IDENTIFIED`, longer than the settle, and the start would report the stale kind.
/// fork issue 183
fn probe_acquisition_age(
    now: std::time::Instant,
    managed_start_probe_until: Option<std::time::Instant>,
    acquisition_age: Option<std::time::Duration>,
) -> Option<std::time::Duration> {
    if managed_start_probe_until.is_some_and(|until| now < until) {
        Some(std::time::Duration::ZERO)
    } else {
        acquisition_age
    }
}

fn managed_start_probe_until(
    window: &Mutex<Option<std::time::Instant>>,
) -> Option<std::time::Instant> {
    window.lock().ok().and_then(|until| *until)
}

fn active_pending_release(
    pending_release: &Mutex<Option<PendingAgentRelease>>,
    now: std::time::Instant,
) -> Option<Agent> {
    let mut pending_release = pending_release.lock().ok()?;
    match *pending_release {
        Some(pending) if now < pending.until => Some(pending.agent),
        Some(_) => {
            *pending_release = None;
            None
        }
        None => None,
    }
}

async fn publish_state_changed_event(
    state_events: mpsc::Sender<AppEvent>,
    pane_id: PaneId,
    agent: Option<Agent>,
    state: AgentState,
    visible_blocker: bool,
    visible_working: bool,
    background_work: bool,
    blocked_reason: Option<crate::detect::BlockedReason>,
    process_exited: bool,
    observed_at: std::time::Instant,
) {
    // This runs on the async detector task, not the PTY reader thread.
    // Waiting for queue space here preserves correctness-critical state transitions
    // without blocking pane I/O.
    if let Err(e) = state_events
        .send(AppEvent::StateChanged {
            pane_id,
            agent,
            state,
            visible_blocker,
            visible_working,
            background_work,
            blocked_reason,
            process_exited,
            observed_at,
        })
        .await
    {
        warn!(
            pane = pane_id.raw(),
            err = %e,
            "failed to deliver StateChanged event"
        );
    }
}

async fn publish_agent_process_detected_event(
    state_events: mpsc::Sender<AppEvent>,
    pane_id: PaneId,
    agent: Agent,
    observed_at: std::time::Instant,
    replaced_process: bool,
) {
    if let Err(e) = state_events
        .send(AppEvent::AgentProcessDetected {
            pane_id,
            agent,
            observed_at,
            replaced_process,
        })
        .await
    {
        warn!(
            pane = pane_id.raw(),
            err = %e,
            "failed to deliver AgentProcessDetected event"
        );
    }
}

async fn publish_codex_prompt_observation(
    state_events: &mpsc::Sender<AppEvent>,
    pane_id: PaneId,
    agent: Option<Agent>,
    content: &str,
    detection: Option<&crate::detect::AgentDetection>,
    process_exited: bool,
    last_ready: &mut bool,
) {
    let ready = agent == Some(Agent::Codex)
        && !process_exited
        && detection.is_some_and(|detection| detection.state == AgentState::Unknown)
        && codex_prompt_ready(content);
    if ready == *last_ready {
        return;
    }
    *last_ready = ready;
    if let Err(err) = state_events
        .send(AppEvent::CodexPromptObserved { pane_id, ready })
        .await
    {
        warn!(pane = pane_id.raw(), %err, "failed to deliver Codex prompt observation");
    }
}

/// Publishes the number of background items a Claude screen lists whenever it
/// changes (fork issue 172). `last` starts at `u8::MAX` so the first look at a
/// new agent always publishes, which also clears a count a previous agent left.
async fn publish_background_count_observation(
    state_events: &mpsc::Sender<AppEvent>,
    pane_id: PaneId,
    agent: Option<Agent>,
    content: &str,
    process_exited: bool,
    last: &mut u8,
) {
    let count = if process_exited {
        0
    } else {
        crate::detect::background_count(agent, content)
    };
    if count == *last {
        return;
    }
    *last = count;
    if let Err(err) = state_events
        .send(AppEvent::BackgroundCountObserved { pane_id, count })
        .await
    {
        warn!(pane = pane_id.raw(), %err, "failed to deliver background count observation");
    }
}

/// Reads the command line of the agent a probe identified, once per agent
/// process: on its first sighting, and for an agent already running when this
/// task started (a live handoff or restore carries the agent over without a
/// new sighting). `read_for` remembers which process was read.
async fn publish_agent_launch_once(
    state_events: &mpsc::Sender<AppEvent>,
    pane_id: PaneId,
    pane_pid: u32,
    agent: Option<Agent>,
    agent_process_group: Option<(Agent, u32)>,
    read_for: &mut Option<(Agent, Option<(Agent, u32)>)>,
) {
    let Some(agent) = agent else {
        return;
    };
    if pane_pid == 0 || *read_for == Some((agent, agent_process_group)) {
        return;
    }
    *read_for = Some((agent, agent_process_group));
    let launch = crate::detect::agent_launch(pane_pid, agent);
    if let Err(e) = state_events
        .send(AppEvent::AgentLaunchObserved {
            pane_id,
            agent,
            launch,
        })
        .await
    {
        warn!(
            pane = pane_id.raw(),
            err = %e,
            "failed to deliver AgentLaunchObserved event"
        );
    }
}

/// How often a Claude pane's session is read from Claude Code's registry
/// (fork issue 511). Off the render path; one small file per Claude pane.
const CLAUDE_REGISTRY_READ_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);

/// Reads the session Claude Code's registry names for the Claude process in
/// the pane, at most every [`CLAUDE_REGISTRY_READ_INTERVAL`], and hands it to
/// the app, which takes it only for a pane with no session (fork issue 511).
async fn publish_claude_registry_session(
    state_events: &mpsc::Sender<AppEvent>,
    pane_id: PaneId,
    pane_pid: u32,
    agent: Option<Agent>,
    now: std::time::Instant,
    next_read: &mut Option<std::time::Instant>,
) {
    if agent != Some(Agent::Claude) || pane_pid == 0 {
        *next_read = None;
        return;
    }
    if next_read.is_some_and(|at| now < at) {
        return;
    }
    *next_read = Some(now + CLAUDE_REGISTRY_READ_INTERVAL);
    let Some(session_id) = crate::detect::claude_registry_session(pane_pid) else {
        return;
    };
    if let Err(err) = state_events
        .send(AppEvent::ClaudeRegistrySessionObserved {
            pane_id,
            session_id,
        })
        .await
    {
        warn!(pane = pane_id.raw(), %err, "failed to deliver Claude registry session");
    }
}

#[derive(Debug, Clone, Copy)]
struct AgentDetectionPublishUpdate {
    state: AgentState,
    visible_idle: bool,
    visible_blocker: bool,
    visible_working: bool,
    background_work: bool,
    blocked_reason: Option<crate::detect::BlockedReason>,
    process_exited: bool,
}

/// The per-detection-task "last published" trackers that a publish update
/// mutates together, bundled so `apply_agent_detection_publish_update` stays
/// under clippy's argument-count lint.
struct DetectionPublishTrackers<'a> {
    last_visible_idle: &'a mut bool,
    last_visible_blocker: &'a mut bool,
    last_visible_working: &'a mut bool,
    last_background_work: &'a mut bool,
    last_blocked_reason: &'a mut Option<crate::detect::BlockedReason>,
    last_visible_signal_refresh: &'a mut Option<std::time::Instant>,
}

async fn apply_agent_detection_publish_update(
    state_events: mpsc::Sender<AppEvent>,
    pane_id: PaneId,
    agent: Option<Agent>,
    update: AgentDetectionPublishUpdate,
    observed_at: std::time::Instant,
    state: &mut AgentState,
    trackers: DetectionPublishTrackers<'_>,
    foreground_shell_exit_reported: &mut bool,
) {
    *state = update.state;
    *trackers.last_visible_idle = update.visible_idle;
    *trackers.last_visible_blocker = update.visible_blocker;
    *trackers.last_visible_working = update.visible_working;
    *trackers.last_background_work = update.background_work;
    *trackers.last_blocked_reason = update.blocked_reason;
    *trackers.last_visible_signal_refresh = if update.visible_blocker || update.visible_working {
        Some(observed_at)
    } else {
        None
    };
    if update.process_exited {
        *foreground_shell_exit_reported = true;
    }
    publish_state_changed_event(
        state_events,
        pane_id,
        agent,
        update.state,
        update.visible_blocker,
        update.visible_working,
        update.background_work,
        update.blocked_reason,
        update.process_exited,
        observed_at,
    )
    .await;
}

const AGENT_MISS_CONFIRMATION_ATTEMPTS: u8 = 6;
const SELF_REPORTED_AGENT_SHELL_RECHECK: std::time::Duration = std::time::Duration::from_secs(1);

/// Herdr cannot identify a self-reported agent's process, so the pane's shell
/// returning to an idle prompt is the only sign that the agent exited.
async fn report_self_reported_agent_shell_return(
    active: &AtomicBool,
    pid: u32,
    now: std::time::Instant,
    last_check: &mut Option<std::time::Instant>,
    state_events: &mpsc::Sender<AppEvent>,
    pane_id: PaneId,
) {
    if pid == 0 || !active.load(Ordering::Acquire) {
        *last_check = None;
        return;
    }
    if last_check.is_some_and(|last| now.duration_since(last) < SELF_REPORTED_AGENT_SHELL_RECHECK) {
        return;
    }
    *last_check = Some(now);
    if tokio::task::spawn_blocking(move || crate::detect::pane_shell_is_idle(pid))
        .await
        .unwrap_or(false)
    {
        let _ = state_events
            .send(AppEvent::ReportedAgentShellReturned {
                pane_id,
                observed_at: now,
            })
            .await;
    }
}
// Status reports wake detection without advancing its process recheck cadence.
async fn wait_for_detection_reset(
    delay: std::time::Duration,
    detect_reset: &Notify,
    terminal: &PaneTerminal,
    state_events: &mpsc::Sender<AppEvent>,
    pane_id: PaneId,
) -> bool {
    let tick = tokio::time::sleep(delay);
    tokio::pin!(tick);
    loop {
        tokio::select! {
            _ = &mut tick => return false,
            _ = detect_reset.notified() => return true,
            _ = terminal.program_status_ready.notified() => {}
        }
        for (observed_at, status) in terminal.take_program_status_reports() {
            if state_events
                .send(AppEvent::ProgramStatusChanged {
                    pane_id,
                    status,
                    observed_at,
                })
                .await
                .is_err()
            {
                return false;
            }
        }
    }
}

const PROCESS_RECHECK_IDENTIFIED: std::time::Duration = std::time::Duration::from_secs(5);
const PROCESS_RECHECK_MISSING_FOREGROUND_GROUP: std::time::Duration =
    std::time::Duration::from_secs(30);
const PROCESS_ACQUISITION_WINDOW: std::time::Duration = std::time::Duration::from_secs(8);
const PROCESS_ACQUISITION_FAST_WINDOW: std::time::Duration = std::time::Duration::from_millis(1500);
const PROCESS_ACQUISITION_FAST_RECHECK: std::time::Duration = std::time::Duration::from_millis(500);
const PROCESS_ACQUISITION_SLOW_RECHECK: std::time::Duration = std::time::Duration::from_secs(2);
const PROCESS_ACQUISITION_IDLE_RESET: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug, Clone, Copy)]
struct AgentDetectionPresence {
    current_agent: Option<Agent>,
    consecutive_misses: u8,
}

fn absolute_process_cwd(pid: u32) -> Option<std::path::PathBuf> {
    crate::platform::process_cwd(pid).filter(|cwd| cwd.is_absolute())
}

fn usable_process_cwd(pid: u32) -> Option<std::path::PathBuf> {
    absolute_process_cwd(pid).filter(|cwd| cwd.is_dir())
}

#[cfg(unix)]
fn foreground_member_cwd_different_from_shell(
    shell_pid: u32,
    shell_cwd: Option<&std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    let job = crate::detect::foreground_job(shell_pid)?;
    for process in job.processes {
        if process.pid == shell_pid {
            continue;
        }
        let Some(cwd) = absolute_process_cwd(process.pid) else {
            continue;
        };
        if shell_cwd != Some(&cwd) {
            return Some(cwd);
        }
    }
    None
}

/// The directory of the shell a pane's user is interacting with.
///
/// The pane's own child answers this only when it *is* that shell. A wrapper -
/// `atuin`, a container shim, an agent runner - re-runs the shell inside a PTY
/// of its own and then never leaves the directory it was launched in, so the
/// nested job is consulted first and the direct child is the fallback.
///
/// Takes its lookups so the ordering is testable without a real process tree.
fn resolved_pane_cwd(
    child_pid: u32,
    nested_job: impl FnOnce(u32) -> Option<crate::platform::ForegroundJob>,
    mut cwd_of: impl FnMut(u32) -> Option<std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    if child_pid == 0 {
        return None;
    }
    let Some(job) = nested_job(child_pid) else {
        return cwd_of(child_pid);
    };
    // An agent below the wrapper is the process the user sits in front of. Its
    // MCP servers, language servers and runtimes share its job and may sit in
    // other directories, so no member may stand in for it, and neither may the
    // wrapper's launch directory: when the agent cannot answer (its directory
    // was removed, say) the pane keeps the last directory it knew.
    if let Some((_, _, agent_pid)) = crate::detect::identify_agent_process_in_job(&job) {
        return cwd_of(agent_pid);
    }
    foreground_job_cwd(&job, &mut cwd_of).or_else(|| cwd_of(child_pid))
}

/// `resolved_pane_cwd` against the real process table. `nested_foreground_job`
/// is a no-op where no wrapper can present a nested PTY, so this degrades to the
/// direct child's directory rather than needing a platform branch here.
fn resolved_pane_cwd_now(child_pid: u32) -> Option<std::path::PathBuf> {
    resolved_pane_cwd(
        child_pid,
        crate::platform::nested_foreground_job,
        usable_process_cwd,
    )
}

/// How often a pane re-resolves its working directory.
///
/// Deliberately its own cadence rather than the agent probe's: `cd` is a shell
/// builtin, so it changes no process group and would never trigger a probe. A
/// pane that is `cd`-ed and then left alone still has to report where it is.
const RESOLVED_CWD_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// Re-resolve the pane's directory when the interval has elapsed, so `cwd` can
/// stay a lock-and-clone on the render path.
///
/// `resolve` runs before the lock is taken: the process walk must never be held
/// across it. A resolution that comes back empty leaves the last known
/// directory in place rather than blanking a pane mid-command.
fn refresh_resolved_cwd(
    resolve: impl FnOnce() -> Option<std::path::PathBuf>,
    resolved_cwd: &Arc<Mutex<Option<std::path::PathBuf>>>,
    last_refresh: &mut Option<std::time::Instant>,
    now: std::time::Instant,
) {
    if last_refresh
        .is_some_and(|last| now.saturating_duration_since(last) < RESOLVED_CWD_REFRESH_INTERVAL)
    {
        return;
    }
    *last_refresh = Some(now);

    let Some(resolved) = resolve() else {
        return;
    };
    if let Ok(mut current) = resolved_cwd.lock() {
        if current.as_ref() != Some(&resolved) {
            *current = Some(resolved);
        }
    }
}

/// `refresh_resolved_cwd` against the real process table.
fn refresh_resolved_cwd_now(
    child_pid: u32,
    resolved_cwd: &Arc<Mutex<Option<std::path::PathBuf>>>,
    last_refresh: &mut Option<std::time::Instant>,
    now: std::time::Instant,
) {
    refresh_resolved_cwd(
        || resolved_pane_cwd_now(child_pid),
        resolved_cwd,
        last_refresh,
        now,
    );
}

/// The job's directory: its leader's, falling back to any member that can
/// answer. The leader is the process the user is actually sitting in front of,
/// so a member that merely inherited a different directory must not win.
fn foreground_job_cwd(
    job: &crate::platform::ForegroundJob,
    mut cwd_of: impl FnMut(u32) -> Option<std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    job.processes
        .iter()
        .filter(|process| process.pid == job.process_group_id)
        .chain(job.processes.iter())
        .find_map(|process| cwd_of(process.pid))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForegroundShellAgentAction {
    ObserveProbe,
    HoldBackgroundAgent,
    ReportProcessExit,
    ReportReplacementProcess,
    ClearAgent,
}

fn foreground_shell_agent_action(
    previous_agent: Option<Agent>,
    new_agent: Option<Agent>,
    foreground_is_pane_shell: bool,
    process_exit_reported: bool,
    agent_job: AgentJobStatus,
) -> ForegroundShellAgentAction {
    let Some(previous_agent) = previous_agent else {
        return ForegroundShellAgentAction::ObserveProbe;
    };
    if process_exit_reported {
        return if new_agent == Some(previous_agent) {
            ForegroundShellAgentAction::ReportReplacementProcess
        } else if new_agent.is_none() {
            ForegroundShellAgentAction::ClearAgent
        } else {
            ForegroundShellAgentAction::ObserveProbe
        };
    }
    if agent_job == AgentJobStatus::ReplacedInFront {
        // The held agent's identity must not pass to the new process.
        return ForegroundShellAgentAction::ReportProcessExit;
    }
    if new_agent.is_some() {
        return ForegroundShellAgentAction::ObserveProbe;
    }
    match agent_job {
        AgentJobStatus::Background => return ForegroundShellAgentAction::HoldBackgroundAgent,
        AgentJobStatus::ExitedInBackground => return ForegroundShellAgentAction::ReportProcessExit,
        AgentJobStatus::Unknown | AgentJobStatus::ReplacedInFront => {}
    }

    if foreground_is_pane_shell {
        // Do not clear identity immediately. First publish an idle process-exit
        // transition for the previous agent so notifications and wait-agent callers
        // observe completion before the pane becomes unknown.
        return ForegroundShellAgentAction::ReportProcessExit;
    }

    ForegroundShellAgentAction::ObserveProbe
}

/// Drops retained OSC evidence when changing away from an identified agent.
/// First acquisition keeps bytes that the newly identified process may have
/// emitted before the process probe recognized it.
fn clear_osc_evidence_for_agent_transition(terminal: &PaneTerminal, previous_agent: Option<Agent>) {
    if previous_agent.is_some() {
        terminal.clear_agent_osc_state();
    }
}

fn apply_foreground_shell_agent_action(
    agent_presence: &mut AgentDetectionPresence,
    action: ForegroundShellAgentAction,
    previous_agent: Option<Agent>,
    new_agent: Option<Agent>,
    pending_foreground_shell_clear: &mut bool,
    foreground_shell_exit_reported: &mut bool,
) -> bool {
    match action {
        ForegroundShellAgentAction::ReportReplacementProcess => {
            *pending_foreground_shell_clear = false;
            *foreground_shell_exit_reported = false;
            agent_presence.observe_process_probe(previous_agent);
            true
        }
        ForegroundShellAgentAction::HoldBackgroundAgent => {
            *pending_foreground_shell_clear = false;
            *foreground_shell_exit_reported = false;
            agent_presence.observe_process_probe(previous_agent)
        }
        ForegroundShellAgentAction::ReportProcessExit => {
            *pending_foreground_shell_clear = true;
            false
        }
        ForegroundShellAgentAction::ClearAgent => {
            *pending_foreground_shell_clear = false;
            *foreground_shell_exit_reported = false;
            agent_presence.clear_current_agent()
        }
        ForegroundShellAgentAction::ObserveProbe => {
            *pending_foreground_shell_clear = false;
            *foreground_shell_exit_reported = false;
            agent_presence.observe_process_probe(new_agent)
        }
    }
}

/// Process facts used to tell a backgrounded agent from an exited one.
trait AgentProcessLiveness {
    fn start_token(&self, pid: u32) -> Option<u64>;
    fn live_process_group(&self, shell_pid: u32, pid: u32, start_token: u64) -> Option<u32>;
}

struct PlatformAgentProcesses;

impl AgentProcessLiveness for PlatformAgentProcesses {
    fn start_token(&self, pid: u32) -> Option<u64> {
        crate::platform::process_start_token(pid)
    }

    fn live_process_group(&self, shell_pid: u32, pid: u32, start_token: u64) -> Option<u32> {
        crate::platform::live_pane_process_group(shell_pid, pid, start_token)
    }
}

/// One foreground probe result, after a suppressed agent has been filtered out.
#[derive(Debug, Clone, Copy)]
struct ForegroundAgentObservation {
    shell_pid: u32,
    agent: Option<Agent>,
    agent_pid: Option<u32>,
    process_group_id: Option<u32>,
    foreground_is_pane_shell: bool,
}

/// Applies one foreground probe to the pane's agent presence. Returns the
/// chosen action and whether the current agent changed.
fn observe_foreground_agent(
    agent_presence: &mut AgentDetectionPresence,
    agent_job: &mut AgentJobTracker,
    pending_foreground_shell_clear: &mut bool,
    foreground_shell_exit_reported: &mut bool,
    observation: ForegroundAgentObservation,
    processes: &impl AgentProcessLiveness,
    pane_id: PaneId,
) -> (ForegroundShellAgentAction, bool) {
    let previous_agent = agent_presence.current_agent();
    let same_agent_in_front = previous_agent.is_some()
        && observation.agent == previous_agent
        && !*foreground_shell_exit_reported;
    let agent_job_status = if same_agent_in_front
        && agent_job.replaced_in_front(observation.agent_pid, |pid| processes.start_token(pid))
    {
        AgentJobStatus::ReplacedInFront
    } else {
        agent_job.status(
            previous_agent.is_some()
                && observation.agent.is_none()
                && !*foreground_shell_exit_reported,
            observation.shell_pid,
            observation.process_group_id,
            |shell_pid, pid, start_token| processes.live_process_group(shell_pid, pid, start_token),
        )
    };
    let action = foreground_shell_agent_action(
        previous_agent,
        observation.agent,
        observation.foreground_is_pane_shell,
        *foreground_shell_exit_reported,
        agent_job_status,
    );
    let changed = apply_foreground_shell_agent_action(
        agent_presence,
        action,
        previous_agent,
        observation.agent,
        pending_foreground_shell_clear,
        foreground_shell_exit_reported,
    );
    let was_in_background = agent_job.in_background();
    agent_job.observe(
        agent_job_status,
        agent_presence.current_agent(),
        observation.agent,
        observation.agent_pid,
        |pid| processes.start_token(pid),
    );
    if was_in_background != agent_job.in_background() {
        info!(
            pane = pane_id.raw(),
            agent = ?agent_presence.current_agent(),
            in_background = agent_job.in_background(),
            "agent job foreground changed"
        );
    }
    (action, changed)
}

fn detected_verdict_unless_program_authority(
    terminal: &PaneTerminal,
    authority: &AtomicU8,
) -> terminal::DetectedVerdict {
    if authority.load(Ordering::Acquire) == DetectionAuthority::Program as u8 {
        terminal::DetectedVerdict::default()
    } else {
        terminal.detected_verdict()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetectionAuthority {
    Process,
    Hook,
    Program,
}

/// Lifecycle-hook authority normally skips steady-state probes, but a held
/// agent is invisible to its hooks once killed, so it keeps the probe cadence.
fn should_check_foreground_process(
    lifecycle_authority_active: bool,
    agent_held_in_background: bool,
    input: ProcessProbeInput,
) -> bool {
    (agent_held_in_background
        || !should_skip_process_probe_for_lifecycle_authority(lifecycle_authority_active, input))
        && should_probe_foreground_job(input)
}

#[derive(Debug, Clone, Copy)]
struct ProcessProbeInput {
    current_agent: Option<Agent>,
    suppressed_agent: Option<Agent>,
    foreground_pgid: Option<u32>,
    last_foreground_pgid: Option<u32>,
    has_process_probe: bool,
    acquisition_age: Option<std::time::Duration>,
    pending_foreground_shell_clear: bool,
    pending_restore_probe: bool,
    elapsed_since_process_check: std::time::Duration,
}

fn foreground_group_changed(
    foreground_pgid: Option<u32>,
    last_foreground_pgid: Option<u32>,
) -> bool {
    foreground_pgid != last_foreground_pgid
        && (foreground_pgid.is_some() || last_foreground_pgid.is_some())
}

// Only kernel-observed foreground groups drive change detection. Remembering an
// inferred group would look like a change on every tick while the kernel stays silent.
fn process_group_for_change_tracking(
    observed_foreground_pgid: Option<u32>,
    probed_process_group_id: Option<u32>,
) -> Option<u32> {
    observed_foreground_pgid?;
    probed_process_group_id.or(observed_foreground_pgid)
}

fn should_skip_process_probe_for_lifecycle_authority(
    full_lifecycle_authority_active: bool,
    input: ProcessProbeInput,
) -> bool {
    full_lifecycle_authority_active
        && input.foreground_pgid.is_some()
        && !input.pending_foreground_shell_clear
        && input.suppressed_agent.is_none()
        && input.has_process_probe
        && !foreground_group_changed(input.foreground_pgid, input.last_foreground_pgid)
}

#[cfg(any(windows, test))]
fn should_observe_foreground_process_group(
    lifecycle_authority: bool,
    content_changed: bool,
    elapsed: std::time::Duration,
    input: ProcessProbeInput,
) -> bool {
    !input.has_process_probe
        || input.current_agent.is_none()
        || input.suppressed_agent.is_some()
        || input.pending_foreground_shell_clear
        || input.pending_restore_probe
        || content_changed
        || (lifecycle_authority && elapsed >= PROCESS_RECHECK_IDENTIFIED)
        || (!lifecycle_authority && input.elapsed_since_process_check >= PROCESS_RECHECK_IDENTIFIED)
}

fn should_probe_foreground_job(input: ProcessProbeInput) -> bool {
    if input.pending_foreground_shell_clear || input.pending_restore_probe {
        return true;
    }

    let foreground_group_changed =
        foreground_group_changed(input.foreground_pgid, input.last_foreground_pgid);

    if input.suppressed_agent.is_some() {
        return !input.has_process_probe || foreground_group_changed;
    }

    if let Some(acquisition_age) = input.acquisition_age {
        let acquisition_interval = if acquisition_age <= PROCESS_ACQUISITION_FAST_WINDOW {
            PROCESS_ACQUISITION_FAST_RECHECK
        } else {
            PROCESS_ACQUISITION_SLOW_RECHECK
        };
        if acquisition_age <= PROCESS_ACQUISITION_WINDOW
            && input.elapsed_since_process_check >= acquisition_interval
        {
            return true;
        }
    }

    if input.current_agent.is_none() {
        return !input.has_process_probe
            || foreground_group_changed
            || (input.foreground_pgid.is_none()
                && input.elapsed_since_process_check >= PROCESS_RECHECK_MISSING_FOREGROUND_GROUP);
    }

    foreground_group_changed || input.elapsed_since_process_check >= PROCESS_RECHECK_IDENTIFIED
}

fn sync_content_change_acquisition(
    current_agent: Option<Agent>,
    suppressed_agent: Option<Agent>,
    process_group_changed: bool,
    content_changed: bool,
    now: std::time::Instant,
    acquisition_started_at: &mut Option<std::time::Instant>,
    last_content_change_at: &mut Option<std::time::Instant>,
) {
    if current_agent.is_some() || suppressed_agent.is_some() || process_group_changed {
        return;
    }

    if content_changed {
        let should_start = acquisition_started_at.is_none_or(|started| {
            now.duration_since(started) > PROCESS_ACQUISITION_WINDOW
                && last_content_change_at.is_none_or(|last_change| {
                    now.duration_since(last_change) >= PROCESS_ACQUISITION_IDLE_RESET
                })
        });
        if should_start {
            *acquisition_started_at = Some(now);
        }
        *last_content_change_at = Some(now);
        return;
    }

    let Some(acquisition_started) = *acquisition_started_at else {
        return;
    };
    let Some(last_content_change) = *last_content_change_at else {
        return;
    };

    if now.duration_since(acquisition_started) > PROCESS_ACQUISITION_WINDOW
        && now.duration_since(last_content_change) >= PROCESS_ACQUISITION_IDLE_RESET
    {
        *acquisition_started_at = None;
        *last_content_change_at = None;
    }
}

#[derive(Debug, Clone)]
struct ProcessProbeResult {
    process_group_id: Option<u32>,
    /// The process group the agent was identified in, when that was a PTY
    /// below the pane's own. `None` for every pane that identified normally,
    /// which is what keeps the reported facts of an unwrapped pane unchanged.
    /// Unix-only: no Windows wrapper presents a nested PTY to descend into.
    #[cfg(unix)]
    nested_process_group_id: Option<u32>,
    /// The shell a recognised PTY wrapper hosts, when the pane's own job is
    /// that wrapper. The wrapper keeps the pane's foreground group fixed, so
    /// the hosted shell's foreground group is the only sign a command started.
    #[cfg(unix)]
    wrapped_shell: Option<WrappedShell>,
    foreground_is_pane_shell: bool,
    agent: Option<Agent>,
    /// The process that identified as `agent`, which need not lead its job.
    agent_pid: Option<u32>,
    process_name: Option<String>,
}

impl ProcessProbeResult {
    /// The identified agent and the process group it runs in: the nested job
    /// behind a PTY wrapper, whose own group never changes, else the pane's.
    fn agent_process_group(&self) -> Option<(Agent, u32)> {
        #[cfg(unix)]
        let group = self.nested_process_group_id.or(self.process_group_id);
        #[cfg(not(unix))]
        let group = self.process_group_id;
        self.agent.zip(group)
    }
}

/// The shell a PTY wrapper hosts, and its PTY's foreground group when probed.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WrappedShell {
    pid: u32,
    foreground_pgid: u32,
}

/// Watches the foreground group of the shell a PTY wrapper hosts.
///
/// An unwrapped pane notices a command starting because its own foreground
/// group changes. A wrapped pane's foreground group is the wrapper's for good,
/// so without this an agent launched there is found only if a content-driven
/// acquisition window happens to cover its start. `poll` costs one foreground
/// group lookup per tick, and only for a pane whose last probe found a wrapper.
#[cfg(unix)]
#[derive(Debug, Default)]
struct WrappedShellWatch {
    shell: Option<WrappedShell>,
}

#[cfg(unix)]
impl WrappedShellWatch {
    /// Take the wrapped shell a fresh probe saw, and the group it saw in front.
    fn observe(&mut self, probed: Option<WrappedShell>) {
        self.shell = probed;
    }

    /// Whether the wrapped shell's foreground group moved since it was last
    /// seen. A shell that is gone reads as a change, so the pane re-probes.
    fn poll(&mut self, foreground_pgid: impl FnOnce(u32) -> Option<u32>) -> bool {
        let Some(shell) = self.shell.as_mut() else {
            return false;
        };
        match foreground_pgid(shell.pid) {
            Some(pgid) if pgid == shell.foreground_pgid => false,
            Some(pgid) => {
                shell.foreground_pgid = pgid;
                true
            }
            None => {
                self.shell = None;
                true
            }
        }
    }

    fn clear(&mut self) {
        self.shell = None;
    }
}

fn agent_hint_for_foreground_job_members(
    job: &crate::platform::ForegroundJob,
    read_hint: impl Fn(u32) -> Option<Agent>,
) -> Option<(Agent, u32)> {
    read_hint(job.process_group_id)
        .map(|agent| (agent, job.process_group_id))
        .or_else(|| agent_hint_for_non_leader_foreground_job_members(job, read_hint))
}

fn agent_hint_for_non_leader_foreground_job_members(
    job: &crate::platform::ForegroundJob,
    read_hint: impl Fn(u32) -> Option<Agent>,
) -> Option<(Agent, u32)> {
    job.processes
        .iter()
        .filter(|process| process.pid != job.process_group_id)
        .find_map(|process| read_hint(process.pid).map(|agent| (agent, process.pid)))
}

fn identify_process_group_leader_in_job(
    job: &crate::platform::ForegroundJob,
) -> Option<(Agent, String)> {
    let leader = job
        .processes
        .iter()
        .find(|process| process.pid == job.process_group_id)?;
    let leader_job = crate::platform::ForegroundJob {
        process_group_id: job.process_group_id,
        processes: vec![leader.clone()],
    };
    crate::detect::identify_agent_in_job(&leader_job)
}

fn process_probe_result(
    job: &crate::platform::ForegroundJob,
    pid: u32,
    (agent, process_name, agent_pid): (Agent, String, u32),
) -> ProcessProbeResult {
    ProcessProbeResult {
        process_group_id: Some(job.process_group_id),
        #[cfg(unix)]
        nested_process_group_id: None,
        #[cfg(unix)]
        wrapped_shell: None,
        foreground_is_pane_shell: job.processes.iter().any(|process| process.pid == pid),
        agent: Some(agent),
        agent_pid: Some(agent_pid),
        process_name: Some(process_name),
    }
}

/// Result for an agent identified behind a recognised PTY wrapper.
///
/// The agent, its pid, its process name and — through `foreground_is_pane_shell` — which
/// process holds the foreground come from `nested_job`, the job the agent was
/// actually identified in, and `nested_process_group_id` carries that job on so
/// the working directory the pane reports follows it too.
///
/// The tracked process group stays the pane's own: the nested group never
/// appears on the pane's PTY, so tracking it would read as a foreground change
/// on every tick and re-probe the pane continuously.
fn nested_process_probe_result(
    job: &crate::platform::ForegroundJob,
    shell_pid: u32,
    nested_job: &crate::platform::ForegroundJob,
    pid: u32,
    (agent, process_name, agent_pid): (Agent, String, u32),
) -> ProcessProbeResult {
    #[cfg(not(unix))]
    let _ = shell_pid;
    ProcessProbeResult {
        agent_pid: Some(agent_pid),
        process_group_id: Some(job.process_group_id),
        #[cfg(unix)]
        nested_process_group_id: Some(nested_job.process_group_id),
        #[cfg(unix)]
        wrapped_shell: Some(WrappedShell {
            pid: shell_pid,
            foreground_pgid: nested_job.process_group_id,
        }),
        foreground_is_pane_shell: nested_job
            .processes
            .iter()
            .any(|process| process.pid == pid),
        agent: Some(agent),
        process_name: Some(process_name),
    }
}

fn hinted_process_probe_result(
    job: &crate::platform::ForegroundJob,
    pid: u32,
    (agent, agent_pid): (Agent, u32),
) -> ProcessProbeResult {
    process_probe_result(
        job,
        pid,
        (
            agent,
            crate::detect::agent_label(agent).to_string(),
            agent_pid,
        ),
    )
}

fn probe_foreground_process_from_jobs(
    pid: u32,
    foreground_pgid: Option<u32>,
    leader_job: Option<crate::platform::ForegroundJob>,
    foreground_job: impl FnOnce() -> Option<crate::platform::ForegroundJob>,
    nested_foreground_job: impl FnOnce(u32) -> Option<(u32, crate::platform::ForegroundJob)>,
    read_hint: impl Fn(u32) -> Option<Agent> + Copy,
) -> ProcessProbeResult {
    if let Some(job) = leader_job.as_ref() {
        if let Some(hinted) = agent_hint_for_foreground_job_members(job, read_hint) {
            return hinted_process_probe_result(job, pid, hinted);
        }
        if let Some(identified) = crate::detect::identify_agent_process_in_job(job) {
            return process_probe_result(job, pid, identified);
        }
    }

    let foreground_job = foreground_job();
    if let Some(job) = foreground_job.as_ref() {
        if let Some(agent) = read_hint(job.process_group_id) {
            return hinted_process_probe_result(job, pid, (agent, job.process_group_id));
        }
        if let Some((agent, process_name)) = identify_process_group_leader_in_job(job) {
            return process_probe_result(job, pid, (agent, process_name, job.process_group_id));
        }
        if let Some(hinted) = agent_hint_for_non_leader_foreground_job_members(job, read_hint) {
            return hinted_process_probe_result(job, pid, hinted);
        }
        if let Some(identified) = crate::detect::identify_agent_process_in_job(job) {
            return process_probe_result(job, pid, identified);
        }
        #[cfg_attr(not(unix), allow(unused_mut))] // only unix records the wrapped shell
        let mut wrapped_shell = None;
        {
            // Only now, with the pane's own job exhausted, is it worth asking
            // whether a recognised wrapper is hiding the agent one PTY down.
            if let Some((shell_pid, nested_job)) =
                crate::detect::wrapped_shell_job(job, nested_foreground_job)
            {
                if let Some(identified) = crate::detect::identify_agent_process_in_job(&nested_job)
                {
                    return nested_process_probe_result(
                        job,
                        shell_pid,
                        &nested_job,
                        pid,
                        identified,
                    );
                }
                wrapped_shell = Some((shell_pid, nested_job.process_group_id));
            }
        }
        #[cfg(not(unix))]
        let _ = wrapped_shell;
        return ProcessProbeResult {
            process_group_id: Some(job.process_group_id),
            #[cfg(unix)]
            nested_process_group_id: None,
            #[cfg(unix)]
            wrapped_shell: wrapped_shell.map(|(pid, foreground_pgid)| WrappedShell {
                pid,
                foreground_pgid,
            }),
            foreground_is_pane_shell: job.processes.iter().any(|process| process.pid == pid),
            agent: None,
            agent_pid: None,
            process_name: None,
        };
    }

    ProcessProbeResult {
        process_group_id: foreground_pgid,
        #[cfg(unix)]
        nested_process_group_id: None,
        #[cfg(unix)]
        wrapped_shell: None,
        foreground_is_pane_shell: false,
        agent: None,
        agent_pid: None,
        process_name: None,
    }
}

fn probe_foreground_process(pid: u32, foreground_pgid: Option<u32>) -> ProcessProbeResult {
    probe_foreground_process_from_jobs(
        pid,
        foreground_pgid,
        foreground_pgid.and_then(crate::detect::foreground_group_leader_job),
        || crate::detect::foreground_job(pid),
        crate::platform::nested_foreground_job_with_owner,
        crate::platform::process_agent_hint,
    )
}

/// Publishes the agent process detection holds, for the dead-program check
/// before a resume (core-phase3 D2). Locks only when it changed.
fn publish_agent_program(
    cell: &Mutex<Option<crate::platform::ProgramIdentity>>,
    last: &mut Option<crate::platform::ProgramIdentity>,
    agent_job: &AgentJobTracker,
) {
    let now = agent_job
        .process()
        .map(|(pid, started)| crate::platform::ProgramIdentity { pid, started });
    if now != *last {
        *last = now;
        if let Ok(mut cell) = cell.lock() {
            *cell = now;
        }
    }
}

/// Publish the process group an agent was identified in below the pane's own
/// PTY, so the working directory the pane reports follows that job instead of
/// the wrapper's. Zero means the pane identified from its own foreground job,
/// or identified nothing.
#[cfg(unix)]
fn publish_nested_agent_process_group(cell: &AtomicU32, probe: &ProcessProbeResult) {
    cell.store(
        probe.nested_process_group_id.unwrap_or(0),
        Ordering::Relaxed,
    );
}

#[cfg(unix)]
// Handoff detection needs both the write-bracketed text revision and detection epoch.
#[allow(clippy::too_many_arguments)]
fn spawn_basic_detection_task(
    pane_id: PaneId,
    child_pid: Arc<AtomicU32>,
    nested_agent_process_group_id: Arc<AtomicU32>,
    resolved_cwd: Arc<Mutex<Option<std::path::PathBuf>>>,
    terminal: Arc<PaneTerminal>,
    content_seq: Arc<AtomicU64>,
    detection_content_seq: Arc<AtomicU64>,
    detection_authority: Arc<AtomicU8>,
    self_reported_agent_active: Arc<AtomicBool>,
    managed_start_probe_window: Arc<Mutex<Option<std::time::Instant>>>,
    agent_program: Arc<Mutex<Option<crate::platform::ProgramIdentity>>>,
    state_events: mpsc::Sender<AppEvent>,
    agent_seed: Option<(Agent, AgentState)>,
) -> (
    tokio::task::AbortHandle,
    Arc<Notify>,
    Arc<Mutex<Option<PendingAgentRelease>>>,
) {
    let detect_reset_notify = Arc::new(Notify::new());
    let detect_reset = detect_reset_notify.clone();
    let pending_release = Arc::new(Mutex::new(None));
    let pending_release_for_task = pending_release.clone();

    let handle = tokio::spawn(async move {
        // Seeding the pre-handoff agent keeps the first process probe from
        // treating the surviving agent as newly identified, which would
        // publish Idle over the state restored from the handoff manifest.
        let seed = BasicDetectionSeedInit::from_agent_seed(agent_seed);
        let mut agent_presence = AgentDetectionPresence::from_agent(seed.agent);
        let mut state = seed.state;
        let mut last_visible_idle = seed.last_visible_idle;
        let mut last_visible_blocker = seed.last_visible_blocker;
        let mut last_visible_working = seed.last_visible_working;
        let mut last_background_work = seed.last_background_work;
        let mut last_blocked_reason = None;
        let mut seeded_hold = seed.agent.is_some();
        let mut last_visible_signal_refresh = None;
        let mut last_process_check = std::time::Instant::now();
        let mut last_foreground_pgid = None;
        let mut launch_read_for: Option<(Agent, Option<(Agent, u32)>)> = None;
        let mut claude_registry_next_read: Option<std::time::Instant> = None;
        let mut wrapped_shell_watch = WrappedShellWatch::default();
        let mut has_process_probe = false;
        let mut acquisition_started_at = None;
        let mut last_content_change_at = None;
        let mut pending_foreground_shell_clear = false;
        let mut foreground_shell_exit_reported = false;
        let mut release_was_active = false;
        let mut last_detection_text = DetectionTextCache::default();
        let mut last_screen_scan_detection_content_seq = None;
        let mut agent_startup_grace_until = None;
        let mut pending_idle = PendingIdleConfirmation::default();
        let mut last_codex_prompt_ready = false;
        let mut last_background_count = u8::MAX;
        let mut last_self_reported_shell_check = None;
        let mut agent_job = AgentJobTracker::default();
        let mut last_agent_program = None;
        let mut last_resolved_cwd_refresh = None;

        loop {
            let sleep_duration = if pending_idle.active() {
                AGENT_PENDING_IDLE_RECHECK
            } else {
                std::time::Duration::from_millis(300)
            };
            if wait_for_detection_reset(
                sleep_duration,
                &detect_reset,
                &terminal,
                &state_events,
                pane_id,
            )
            .await
            {
                publish_codex_prompt_observation(
                    &state_events,
                    pane_id,
                    Some(Agent::Codex),
                    "",
                    None,
                    false,
                    &mut last_codex_prompt_ready,
                )
                .await;
                agent_presence = AgentDetectionPresence::from_agent(None);
                state = AgentState::Unknown;
                seeded_hold = false;
                last_visible_idle = false;
                last_visible_blocker = false;
                last_visible_working = false;
                last_background_work = false;
                last_blocked_reason = None;
                last_visible_signal_refresh = None;
                last_process_check = std::time::Instant::now();
                last_foreground_pgid = None;
                wrapped_shell_watch.clear();
                has_process_probe = false;
                acquisition_started_at = None;
                last_content_change_at = None;
                pending_foreground_shell_clear = false;
                foreground_shell_exit_reported = false;
                release_was_active = false;
                last_detection_text.clear();
                last_screen_scan_detection_content_seq = None;
                agent_startup_grace_until = None;
                pending_idle.clear();
                agent_job = AgentJobTracker::default();
            }

            let now = std::time::Instant::now();
            let suppressed_agent = active_pending_release(&pending_release_for_task, now);
            if suppressed_agent.is_none() && release_was_active {
                has_process_probe = false;
                acquisition_started_at = None;
                last_content_change_at = None;
            }
            release_was_active = suppressed_agent.is_some();
            let pid = child_pid.load(Ordering::Acquire);
            refresh_resolved_cwd_now(pid, &resolved_cwd, &mut last_resolved_cwd_refresh, now);
            let mut agent_changed = false;
            let mut agent = agent_presence.current_agent();
            let authority = detection_authority.load(Ordering::Acquire);
            report_self_reported_agent_shell_return(
                &self_reported_agent_active,
                pid,
                now,
                &mut last_self_reported_shell_check,
                &state_events,
                pane_id,
            )
            .await;
            if authority == DetectionAuthority::Program as u8 {
                continue;
            }
            let lifecycle_authority_active = authority == DetectionAuthority::Hook as u8;
            let foreground_pgid = (pid > 0)
                .then(|| crate::detect::foreground_process_group_id(pid))
                .flatten();
            let wrapped_shell_changed =
                pid > 0 && wrapped_shell_watch.poll(crate::detect::foreground_process_group_id);
            let process_group_changed =
                foreground_group_changed(foreground_pgid, last_foreground_pgid)
                    || wrapped_shell_changed;
            let should_check_process = pid > 0 && {
                let process_probe_input = ProcessProbeInput {
                    current_agent: agent,
                    suppressed_agent,
                    foreground_pgid,
                    last_foreground_pgid,
                    has_process_probe,
                    acquisition_age: probe_acquisition_age(
                        now,
                        managed_start_probe_until(&managed_start_probe_window),
                        acquisition_started_at.map(|started| now.duration_since(started)),
                    ),
                    pending_foreground_shell_clear,
                    pending_restore_probe: false,
                    elapsed_since_process_check: now.duration_since(last_process_check),
                };
                wrapped_shell_changed
                    || should_check_foreground_process(
                        lifecycle_authority_active,
                        agent_job.in_background(),
                        process_probe_input,
                    )
            };

            if should_check_process {
                last_process_check = now;
                let had_process_probe = has_process_probe;
                has_process_probe = true;
                let probe = probe_foreground_process(pid, foreground_pgid);
                publish_nested_agent_process_group(&nested_agent_process_group_id, &probe);
                wrapped_shell_watch.observe(probe.wrapped_shell);
                let process_group_id = probe.process_group_id;
                let tracked_process_group_id =
                    process_group_for_change_tracking(foreground_pgid, process_group_id);
                let foreground_is_pane_shell = probe.foreground_is_pane_shell;
                let mut new_agent = probe.agent;
                if let Some(suppressed_agent) = suppressed_agent {
                    if new_agent == Some(suppressed_agent) {
                        new_agent = None;
                    } else if let Ok(mut pending_release) = pending_release_for_task.lock() {
                        *pending_release = None;
                    }
                }
                let previous_agent = agent_presence.current_agent();
                let (foreground_action, changed) = observe_foreground_agent(
                    &mut agent_presence,
                    &mut agent_job,
                    &mut pending_foreground_shell_clear,
                    &mut foreground_shell_exit_reported,
                    ForegroundAgentObservation {
                        shell_pid: pid,
                        agent: new_agent,
                        agent_pid: new_agent.and(probe.agent_pid),
                        process_group_id,
                        foreground_is_pane_shell,
                    },
                    &PlatformAgentProcesses,
                    pane_id,
                );
                publish_agent_program(&agent_program, &mut last_agent_program, &agent_job);
                last_foreground_pgid = tracked_process_group_id;
                if new_agent.is_some() {
                    acquisition_started_at = None;
                    last_content_change_at = None;
                } else if agent_presence.current_agent().is_none()
                    && had_process_probe
                    && process_group_changed
                {
                    acquisition_started_at = Some(now);
                }
                if changed {
                    agent = agent_presence.current_agent();
                    agent_changed = previous_agent != agent
                        || foreground_action
                            == ForegroundShellAgentAction::ReportReplacementProcess;
                    if agent_changed {
                        pending_idle.clear();
                        last_codex_prompt_ready = false;
                        last_background_count = u8::MAX;
                        last_screen_scan_detection_content_seq = None;
                        // A replacement agent must not inherit OSC evidence
                        // from the previous process; a first acquisition keeps
                        // the evidence its own process already emitted.
                        clear_osc_evidence_for_agent_transition(&terminal, previous_agent);
                        if let Some(agent) = agent {
                            agent_startup_grace_until = Some(now + AGENT_STARTUP_GRACE_WINDOW);
                            state = AgentState::Unknown;
                            last_visible_idle = false;
                            last_visible_blocker = false;
                            last_visible_working = false;
                            last_blocked_reason = None;
                            last_visible_signal_refresh = None;
                            publish_agent_process_detected_event(
                                state_events.clone(),
                                pane_id,
                                agent,
                                now,
                                foreground_action
                                    == ForegroundShellAgentAction::ReportReplacementProcess,
                            )
                            .await;
                        } else {
                            agent_startup_grace_until = None;
                        }
                    }
                }
                let agent_process_group = new_agent.and(probe.agent_process_group());
                publish_agent_launch_once(
                    &state_events,
                    pane_id,
                    pid,
                    new_agent.filter(|probed| agent == Some(*probed)),
                    agent_process_group,
                    &mut launch_read_for,
                )
                .await;
            }

            publish_claude_registry_session(
                &state_events,
                pane_id,
                pid,
                agent,
                now,
                &mut claude_registry_next_read,
            )
            .await;

            let process_exited = pending_foreground_shell_clear
                && agent.is_some()
                && !foreground_shell_exit_reported;

            // The visible screen belongs to another job while the agent waits
            // in the background, so it says nothing about the agent's state.
            if (lifecycle_authority_active || agent_job.in_background()) && !process_exited {
                pending_idle.clear();
                continue;
            }

            if let Some(until) = agent_startup_grace_until {
                if process_exited {
                    agent_startup_grace_until = None;
                    pending_idle.clear();
                } else {
                    if now < until {
                        pending_idle.clear();
                        continue;
                    }
                    agent_startup_grace_until = None;
                    last_screen_scan_detection_content_seq = None;
                    pending_idle.clear();
                    continue;
                }
            }

            let current_detection_content_seq = if agent.is_some() {
                Some(detection_content_seq.load(Ordering::Relaxed))
            } else {
                None
            };
            match decide_detection_screen_read(DetectionScreenReadInput {
                state,
                agent,
                pending_idle_active: pending_idle.active(),
                agent_changed,
                process_exited,
                current_detection_content_seq,
                last_screen_scan_detection_content_seq,
            }) {
                DetectionScreenReadDecision::Read => {}
                DetectionScreenReadDecision::Skip => continue,
            }

            let content_changed = last_detection_text
                .refresh(agent, &content_seq, || terminal.detection_text_for_cache());
            let content = &last_detection_text.text;
            last_screen_scan_detection_content_seq = current_detection_content_seq;
            let osc_title = terminal.agent_osc_title();
            let osc_progress = terminal.agent_osc_progress();
            let osc_status = terminal.agent_osc_status();
            let screen_detection = detection_update_for_publish_with_osc(
                agent,
                content,
                &osc_title,
                &osc_progress,
                &osc_status,
                process_exited,
            );
            publish_codex_prompt_observation(
                &state_events,
                pane_id,
                agent,
                content,
                screen_detection.as_ref(),
                process_exited,
                &mut last_codex_prompt_ready,
            )
            .await;
            publish_background_count_observation(
                &state_events,
                pane_id,
                agent,
                content,
                process_exited,
                &mut last_background_count,
            )
            .await;
            let Some(screen_detection) = screen_detection else {
                if seeded_hold {
                    if !process_exited && should_hold_seeded_detection(true, content) {
                        pending_idle.clear();
                        continue;
                    }
                    seeded_hold = false;
                }
                pending_idle.clear();
                continue;
            };
            sync_content_change_acquisition(
                agent_presence.current_agent(),
                suppressed_agent,
                process_group_changed,
                content_changed,
                now,
                &mut acquisition_started_at,
                &mut last_content_change_at,
            );
            match decide_screen_detection_publish(
                ScreenDetectionPublishInput {
                    screen_detection,
                    current_state: state,
                    last_visible_idle,
                    last_visible_blocker,
                    last_visible_working,
                    last_background_work,
                    last_blocked_reason,
                    last_visible_signal_refresh,
                    process_exited,
                    agent_changed,
                    now,
                },
                &mut pending_idle,
            ) {
                DetectionPublishDecision::NoPublish => {}
                DetectionPublishDecision::Publish {
                    state: new_state,
                    visible_idle,
                    visible_blocker,
                    visible_working,
                    background_work,
                    blocked_reason,
                    process_exited: publish_process_exited,
                } => {
                    terminal.publish_detected_verdict(terminal::DetectedVerdict {
                        published: true,
                        agent,
                        blocked: new_state == AgentState::Blocked || visible_blocker,
                    });
                    apply_agent_detection_publish_update(
                        state_events.clone(),
                        pane_id,
                        agent,
                        AgentDetectionPublishUpdate {
                            state: new_state,
                            visible_idle,
                            visible_blocker,
                            visible_working,
                            background_work,
                            blocked_reason,
                            process_exited: publish_process_exited,
                        },
                        now,
                        &mut state,
                        DetectionPublishTrackers {
                            last_visible_idle: &mut last_visible_idle,
                            last_visible_blocker: &mut last_visible_blocker,
                            last_visible_working: &mut last_visible_working,
                            last_background_work: &mut last_background_work,
                            last_blocked_reason: &mut last_blocked_reason,
                            last_visible_signal_refresh: &mut last_visible_signal_refresh,
                        },
                        &mut foreground_shell_exit_reported,
                    )
                    .await;
                }
            }
        }
    });

    (handle.abort_handle(), detect_reset_notify, pending_release)
}

impl AgentDetectionPresence {
    fn from_agent(current_agent: Option<Agent>) -> Self {
        Self {
            current_agent,
            consecutive_misses: 0,
        }
    }

    fn current_agent(&self) -> Option<Agent> {
        self.current_agent
    }

    fn clear_current_agent(&mut self) -> bool {
        if self.current_agent.is_none() {
            self.consecutive_misses = 0;
            return false;
        }
        self.current_agent = None;
        self.consecutive_misses = 0;
        true
    }

    fn observe_process_probe(&mut self, identified_agent: Option<Agent>) -> bool {
        match identified_agent {
            Some(agent) => {
                self.consecutive_misses = 0;
                if Some(agent) == self.current_agent {
                    return false;
                }
                self.current_agent = Some(agent);
                true
            }
            None => {
                if self.current_agent.is_none() {
                    self.consecutive_misses = 0;
                    return false;
                }
                self.consecutive_misses = self.consecutive_misses.saturating_add(1);
                if self.consecutive_misses < AGENT_MISS_CONFIRMATION_ATTEMPTS {
                    return false;
                }
                self.current_agent = None;
                self.consecutive_misses = 0;
                true
            }
        }
    }
}

// ---------------------------------------------------------------------------
// PaneRuntime — PTY, parser, channels, background tasks
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct TerminalCompressionWake {
    notify: Arc<Notify>,
    generation: Arc<AtomicU64>,
}

impl TerminalCompressionWake {
    fn wake(&self) {
        self.generation.fetch_add(1, Ordering::Release);
        self.notify.notify_one();
    }
}

/// Drives libghostty-vt's caller-owned compression after terminal activity settles.
struct TerminalCompressionTask {
    wake: TerminalCompressionWake,
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    completed_passes: Arc<AtomicU64>,
    handle: tokio::task::AbortHandle,
}

impl Drop for TerminalCompressionTask {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl TerminalCompressionTask {
    fn spawn(pane_id: PaneId, terminal: Arc<PaneTerminal>) -> Self {
        let wake = TerminalCompressionWake {
            notify: Arc::new(Notify::new()),
            generation: Arc::new(AtomicU64::new(0)),
        };
        let task_notify = wake.notify.clone();
        let task_generation = wake.generation.clone();
        #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
        let completed_passes = Arc::new(AtomicU64::new(0));
        #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
        let task_completed_passes = completed_passes.clone();
        let handle = tokio::spawn(async move {
            run_terminal_compression_task(
                pane_id,
                terminal,
                task_notify,
                task_generation,
                #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
                task_completed_passes,
            )
            .await;
        })
        .abort_handle();
        Self {
            wake,
            #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
            completed_passes,
            handle,
        }
    }

    fn wake(&self) {
        self.wake.wake();
    }

    fn notifier(&self) -> TerminalCompressionWake {
        self.wake.clone()
    }

    fn abort(&self) {
        self.handle.abort();
    }

    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    fn completed_passes(&self) -> u64 {
        self.completed_passes.load(Ordering::Acquire)
    }
}

async fn run_terminal_compression_task(
    pane_id: PaneId,
    terminal: Arc<PaneTerminal>,
    notify: Arc<Notify>,
    generation: Arc<AtomicU64>,
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))] completed_passes: Arc<
        AtomicU64,
    >,
) {
    let mut observed_generation = generation.load(Ordering::Acquire);
    let mut activity = loop {
        match terminal.try_compression_activity() {
            Ok(Some(activity)) => break activity,
            Ok(None) => tokio::time::sleep(TERMINAL_COMPRESSION_IDLE).await,
            Err(err) => {
                warn!(pane = pane_id.raw(), err = %err, "failed to read terminal compression activity");
                return;
            }
        }
    };

    'schedule: loop {
        loop {
            tokio::time::sleep(TERMINAL_COMPRESSION_IDLE).await;
            let current = match terminal.try_compression_activity() {
                Ok(Some(current)) => current,
                Ok(None) => continue,
                Err(err) => {
                    warn!(pane = pane_id.raw(), err = %err, "failed to read terminal compression activity");
                    return;
                }
            };
            let current_generation = generation.load(Ordering::Acquire);
            if activity == current && observed_generation == current_generation {
                break;
            }
            activity = current;
            observed_generation = current_generation;
        }

        loop {
            let current_generation = generation.load(Ordering::Acquire);
            if observed_generation != current_generation {
                observed_generation = current_generation;
                continue 'schedule;
            }

            let permit = match terminal_compression_permits().acquire_owned().await {
                Ok(permit) => permit,
                Err(_) => return,
            };
            let current_generation = generation.load(Ordering::Acquire);
            if observed_generation != current_generation {
                observed_generation = current_generation;
                continue 'schedule;
            }

            let terminal_for_step = terminal.clone();
            let step = spawn_blocking_with_compression_permit(permit, move || {
                terminal_for_step.try_compress_incremental_if_activity(activity)
            })
            .await;
            let step = match step {
                Ok(Ok(step)) => step,
                Ok(Err(err)) => {
                    warn!(pane = pane_id.raw(), err = %err, "failed to compress terminal scrollback");
                    return;
                }
                Err(err) => {
                    warn!(pane = pane_id.raw(), err = %err, "terminal compression worker failed");
                    return;
                }
            };

            match step {
                TerminalCompressionStep::Busy => continue 'schedule,
                TerminalCompressionStep::ActivityChanged(current) => {
                    activity = current;
                    observed_generation = generation.load(Ordering::Acquire);
                    continue 'schedule;
                }
                TerminalCompressionStep::Compressed(
                    crate::ghostty::TerminalCompressionResult::Unsupported,
                ) => return,
                TerminalCompressionStep::Compressed(
                    crate::ghostty::TerminalCompressionResult::Pending,
                ) => tokio::time::sleep(TERMINAL_COMPRESSION_STEP).await,
                TerminalCompressionStep::Compressed(
                    crate::ghostty::TerminalCompressionResult::Complete,
                ) => {
                    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
                    completed_passes.fetch_add(1, Ordering::Release);
                    loop {
                        notify.notified().await;
                        let current_generation = generation.load(Ordering::Acquire);
                        if observed_generation != current_generation {
                            observed_generation = current_generation;
                            continue 'schedule;
                        }
                    }
                }
            }
        }
    }
}

/// The grid size a pane last took (rows, cols, cell width and height px),
/// shared with a core pane's parser thread, which resizes the grid where
/// core's stream says the size changed (fork issue 523).
#[derive(Clone)]
struct GridSize(Arc<Mutex<(u16, u16, u32, u32)>>);

impl GridSize {
    fn new(size: (u16, u16, u32, u32)) -> Self {
        Self(Arc::new(Mutex::new(size)))
    }

    fn get(&self) -> (u16, u16, u32, u32) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set(&self, size: (u16, u16, u32, u32)) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = size;
    }
}

/// The parts of a pane that resize its grid, from the server thread (the
/// layout) or a core pane's parser thread (core's stream, fork issue 523).
struct GridResizer<'a> {
    size: &'a GridSize,
    terminal: &'a PaneTerminal,
    content_write_lock: &'a Mutex<()>,
    content_seq: &'a AtomicU64,
    detection_content_seq: &'a AtomicU64,
}

impl GridResizer<'_> {
    /// Resizes the grid to `size` unless it has it already; the terminal's
    /// answers to the resize, `None` when nothing changed. The check is
    /// repeated under the content lock, so two threads resizing at once end
    /// with the grid at the size recorded last.
    fn resize(&self, size: (u16, u16, u32, u32)) -> Option<Vec<Bytes>> {
        self.update(|_| size)
    }

    /// [`Self::resize`] to what `change` makes of the size the grid has, for
    /// a caller that knows only the rows and columns or only the cell.
    fn update(
        &self,
        change: impl Fn((u16, u16, u32, u32)) -> (u16, u16, u32, u32),
    ) -> Option<Vec<Bytes>> {
        let current = self.size.get();
        if change(current) == current {
            return None;
        }
        let _content_write_guard = match self.content_write_lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let current = self.size.get();
        let size = change(current);
        if size == current {
            return None;
        }
        self.size.set(size);
        self.content_seq.fetch_add(1, Ordering::AcqRel);
        let (rows, cols, cell_width_px, cell_height_px) = size;
        let terminal_responses = self
            .terminal
            .resize(rows, cols, cell_width_px, cell_height_px);
        self.content_seq.fetch_add(1, Ordering::Release);
        drop(_content_write_guard);
        mark_detection_content_changed(self.detection_content_seq);
        Some(terminal_responses)
    }
}

/// PTY runtime for a pane. Owns the terminal, I/O channels, and background tasks.
/// Dropping this aborts async tasks and closes the PTY. An already-running bounded
/// compression step may finish before releasing its terminal reference.
pub struct PaneRuntime {
    pane_id: PaneId,
    terminal: Arc<PaneTerminal>,
    io: PaneIo,
    current_size: GridSize,
    child_pid: Arc<AtomicU32>,
    /// The program as it was right after it started (core-phase3 D2).
    program: Option<crate::platform::ProgramIdentity>,
    /// The agent process detection holds in this pane, published by the
    /// detection task (core-phase3 D2).
    agent_program: Arc<Mutex<Option<crate::platform::ProgramIdentity>>>,
    /// Process group an agent was identified in one PTY below this pane's own,
    /// published by the detection task. Zero when the pane identified normally.
    /// Unix-only: no Windows wrapper presents a nested PTY to descend into.
    #[cfg(unix)]
    nested_agent_process_group_id: Arc<AtomicU32>,
    reported_cwd: Arc<Mutex<Option<std::path::PathBuf>>>,
    /// The folder last seen for a save, not for this Mac's own cwd facts:
    /// a process lookup, or what a program on a core machine reports there
    /// (security review M1).
    persistence_cwd: Arc<Mutex<Option<std::path::PathBuf>>>,
    cwd_process_exited: Arc<AtomicBool>,
    /// Directory of the shell the user is interacting with, published by the
    /// per-pane detection task. Keeps `cwd` a lock-and-clone: resolving it walks
    /// the pane's children to cross a wrapper's nested PTY, which has no place
    /// on a path the sidebar runs per pane per render.
    resolved_cwd: Arc<Mutex<Option<std::path::PathBuf>>>,
    child_wait_completed: Option<Arc<AtomicBool>>,
    kitty_keyboard_flags: Arc<AtomicU16>,
    content_seq: Arc<AtomicU64>,
    content_write_lock: Arc<Mutex<()>>,
    detection_content_seq: Arc<AtomicU64>,
    detection_authority: Arc<AtomicU8>,
    self_reported_agent_active: Arc<AtomicBool>,
    managed_start_probe_window: Arc<Mutex<Option<std::time::Instant>>>,
    detect_reset_notify: Arc<Notify>,
    pending_release: Arc<Mutex<Option<PendingAgentRelease>>>,
    preserve_processes_on_drop: bool,
    /// When input from a user or caller last reached the pane, and whether a
    /// queued Submit is still pending. Automatic writes (terminal replies,
    /// the history harvest, restore launches) leave it alone.
    input: Arc<InputActivity>,
    // Task handles for deterministic shutdown
    compression: TerminalCompressionTask,
    detect_handle: Option<tokio::task::AbortHandle>,
}

#[derive(Clone)]
pub(crate) struct PaneRuntimeInputIdentity(std::sync::Weak<PaneTerminal>);

impl PaneRuntime {
    pub(crate) fn input_terminal_identity(&self) -> PaneRuntimeInputIdentity {
        PaneRuntimeInputIdentity(Arc::downgrade(&self.terminal))
    }

    pub(crate) fn has_input_identity(&self, identity: &PaneRuntimeInputIdentity) -> bool {
        std::sync::Weak::ptr_eq(&Arc::downgrade(&self.terminal), &identity.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelRouting {
    HostScroll,
    MouseReport,
    AlternateScroll,
}

impl Drop for PaneRuntime {
    fn drop(&mut self) {
        // Abort detection task immediately and terminate the owned session.
        // The PTY actor shuts down before the process/session policy runs.
        if let Some(handle) = &self.detect_handle {
            handle.abort();
        }
        self.compression.abort();
        self.io.shutdown();
        if !self.preserve_processes_on_drop {
            let _ = self.io.terminate_session(
                self.pane_id,
                self.child_pid.load(Ordering::Acquire),
                self.child_wait_completed.as_deref(),
            );
        }
    }
}

#[cfg(unix)]
fn truncate_handoff_history(history: String, max_bytes: usize) -> String {
    if history.len() <= max_bytes {
        return history;
    }
    let mut start = history.len().saturating_sub(max_bytes);
    while !history.is_char_boundary(start) {
        start += 1;
    }
    let Some(newline_offset) = history[start..].find('\n') else {
        return String::new();
    };
    start += newline_offset + 1;
    history[start..].to_owned()
}

fn pane_shell(configured_shell: &str) -> String {
    pane_shell_from(configured_shell, std::env::var("SHELL").ok())
}

fn pane_shell_from(configured_shell: &str, env_shell: Option<String>) -> String {
    let configured_shell = configured_shell.trim();
    if !configured_shell.is_empty() {
        return configured_shell.to_string();
    }

    #[cfg(windows)]
    {
        let _ = env_shell;
        default_pane_shell()
    }

    #[cfg(not(windows))]
    env_shell
        .map(|shell| shell.trim().to_string())
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(default_pane_shell)
}

#[cfg(windows)]
fn default_pane_shell() -> String {
    default_windows_pane_shell(std::env::var_os("PATH"))
}

/// Windows has no `$SHELL`, so an unset `[terminal] default_shell` has to name
/// a concrete executable. `powershell.exe` (5.1) is the only one guaranteed to
/// exist, but `pwsh` (7+) is what every other Windows terminal prefers when it
/// is installed. Return the first launchable `pwsh.exe` on `PATH` as a full
/// path so the pane launches exactly the binary that was validated; keep the
/// inbox shell when none is found. An explicit `default_shell` still wins.
#[cfg(any(windows, test))]
fn default_windows_pane_shell(path: Option<std::ffi::OsString>) -> String {
    path.as_deref()
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("pwsh.exe"))
        .find(|candidate| is_windows_executable_file(candidate))
        .and_then(|path| path.into_os_string().into_string().ok())
        .unwrap_or_else(|| "powershell.exe".into())
}

/// Validate that `path` looks like a Windows executable image the current
/// machine can launch: a DOS `MZ` header whose `e_lfanew` points at a `PE\0\0`
/// signature with a non-empty, executable-image COFF header for a compatible
/// machine and a PE32/PE32+ optional header that fits in the file.
///
/// `portable-pty` resolves the configured shell with `Path::exists` and hands
/// it straight to `CreateProcessW`, which does not fall back to later `PATH`
/// entries, so a malformed, DLL, or foreign-architecture `pwsh.exe` must be
/// skipped here instead of selected. Actually launching the candidate is the
/// only way to prove it loads, and this deliberately does not do that.
#[cfg(any(windows, test))]
fn is_windows_executable_file(path: &std::path::Path) -> bool {
    is_windows_executable_file_for_host(path, windows_host_native_machine())
}

/// Native processor architecture of the host. Non-Windows builds only reach
/// this from the cross-platform unit tests, which model an x64 host.
#[cfg(any(windows, test))]
fn windows_host_native_machine() -> u16 {
    #[cfg(windows)]
    {
        crate::platform::native_machine_type()
    }
    #[cfg(not(windows))]
    {
        0x8664
    }
}

#[cfg(any(windows, test))]
fn is_windows_executable_file_for_host(path: &std::path::Path, native_machine: u16) -> bool {
    use std::io::{Read, Seek, SeekFrom};

    const PE_OFFSET_FIELD: usize = 0x3c;
    const DOS_HEADER_LEN: u64 = 0x40;
    const PE_SIGNATURE: &[u8; 4] = b"PE\0\0";
    const COFF_HEADER_LEN: usize = 20;
    const SECTION_HEADER_LEN: u64 = 40;
    const OPTIONAL_HEADER_MAGIC_LEN: u64 = 2;
    const IMAGE_FILE_EXECUTABLE_IMAGE: u16 = 0x0002;
    const IMAGE_FILE_DLL: u16 = 0x2000;

    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(len) = file.metadata().map(|metadata| metadata.len()) else {
        return false;
    };

    let mut dos_header = [0u8; DOS_HEADER_LEN as usize];
    if file.read_exact(&mut dos_header).is_err() || &dos_header[..2] != b"MZ" {
        return false;
    }
    let pe_offset = u32::from_le_bytes([
        dos_header[PE_OFFSET_FIELD],
        dos_header[PE_OFFSET_FIELD + 1],
        dos_header[PE_OFFSET_FIELD + 2],
        dos_header[PE_OFFSET_FIELD + 3],
    ]) as u64;
    let pe_header_len = PE_SIGNATURE.len() as u64 + COFF_HEADER_LEN as u64;
    if pe_offset < DOS_HEADER_LEN || pe_offset.saturating_add(pe_header_len) > len {
        return false;
    }
    if file.seek(SeekFrom::Start(pe_offset)).is_err() {
        return false;
    }

    let mut header = [0u8; 4 + COFF_HEADER_LEN];
    if file.read_exact(&mut header).is_err() || &header[..4] != PE_SIGNATURE {
        return false;
    }
    let machine = u16::from_le_bytes([header[4], header[5]]);
    let number_of_sections = u16::from_le_bytes([header[4 + 2], header[4 + 3]]);
    let optional_header_len = u16::from_le_bytes([header[4 + 16], header[4 + 17]]) as u64;
    let characteristics = u16::from_le_bytes([header[4 + 18], header[4 + 19]]);

    if !windows_executable_machine_is_compatible(machine, native_machine)
        || number_of_sections == 0
        || characteristics & IMAGE_FILE_EXECUTABLE_IMAGE == 0
        || characteristics & IMAGE_FILE_DLL != 0
        || optional_header_len < OPTIONAL_HEADER_MAGIC_LEN
        || pe_offset.saturating_add(
            pe_header_len + optional_header_len + number_of_sections as u64 * SECTION_HEADER_LEN,
        ) > len
    {
        return false;
    }

    let mut magic = [0u8; 2];
    file.read_exact(&mut magic).is_ok() && matches!(u16::from_le_bytes(magic), 0x010b | 0x020b)
}

/// Whether a Windows host can launch a given `IMAGE_FILE_MACHINE_*` image.
/// A native host runs its own architecture; ARM64 Windows also runs x64 and
/// x86 through emulation, and x64 Windows runs x86 through WOW64. An unknown
/// host (detection failed) is treated as the x64 build Herdr ships.
#[cfg(any(windows, test))]
fn windows_executable_machine_is_compatible(machine: u16, native_machine: u16) -> bool {
    const MACHINE_I386: u16 = 0x014c;
    const MACHINE_AMD64: u16 = 0x8664;
    const MACHINE_ARM64: u16 = 0xaa64;

    match native_machine {
        MACHINE_ARM64 => matches!(machine, MACHINE_I386 | MACHINE_AMD64 | MACHINE_ARM64),
        MACHINE_I386 => machine == MACHINE_I386,
        _ => matches!(machine, MACHINE_I386 | MACHINE_AMD64),
    }
}

#[cfg(not(windows))]
fn default_pane_shell() -> String {
    "/bin/sh".into()
}

#[derive(Clone, Copy)]
pub(crate) struct PaneShellConfig<'a> {
    pub(crate) default_shell: &'a str,
    pub(crate) mode: crate::config::ShellModeConfig,
}

impl<'a> PaneShellConfig<'a> {
    pub(crate) fn new(default_shell: &'a str, mode: crate::config::ShellModeConfig) -> Self {
        Self {
            default_shell,
            mode,
        }
    }
}

/// Target platform for shell launch policy. Parameterized (instead of raw
/// `cfg!` checks at each decision point) so every branch stays testable on
/// every host platform.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ShellLaunchTarget {
    Windows,
    Macos,
    OtherUnix,
}

impl ShellLaunchTarget {
    fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::OtherUnix
        }
    }
}

fn shell_mode_uses_login_shell(
    mode: crate::config::ShellModeConfig,
    target: ShellLaunchTarget,
) -> bool {
    match mode {
        crate::config::ShellModeConfig::Auto => target == ShellLaunchTarget::Macos,
        crate::config::ShellModeConfig::Login => true,
        crate::config::ShellModeConfig::NonLogin => false,
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve_shell_for_login_mode(shell: &str) -> io::Result<String> {
    if shell.contains(std::path::MAIN_SEPARATOR) {
        let path = Path::new(shell);
        return is_executable_file(path)
            .then(|| shell.to_string())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("login shell {shell:?} is not executable"),
                )
            });
    }

    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(shell))
                .find(|candidate| is_executable_file(candidate))
        })
        .and_then(|path| path.into_os_string().into_string().ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("login shell {shell:?} was not found on PATH"),
            )
        })
}

/// Sourced via `-NoExit -Command` when launching PowerShell on Windows. It
/// wraps whatever `prompt` function the user's profile left behind so each
/// prompt render appends the cwd as OSC 9;9 — the sequence Windows Terminal
/// and ConEmu standardized for shell integration. PowerShell never updates
/// its Win32 process cwd on `Set-Location`, so the prompt hook updates it when
/// possible before reporting the cwd.
///
/// The snippet must not contain double quotes: powershell.exe parses its
/// command line with its own rules that disagree with the ArgvQuote escaping
/// portable-pty applies, and embedded `\"` sequences get corrupted in
/// transit. Single-quoted strings and `[char]` codes keep the round-trip
/// byte-exact, and the OSC 9;9 payload is emitted unquoted (the original
/// ConEmu form, which the cwd tracker accepts).
///
/// The original prompt must be invoked before any other statement in the
/// wrapper: anything that runs first resets `$?`, so a status-aware user
/// prompt would show success after a failed command (verified on 5.1).
pub(crate) const WINDOWS_POWERSHELL_SHELL_INTEGRATION_COMMAND: &str = r"if ($null -eq $global:__HerdrOriginalPrompt) { $global:__HerdrOriginalPrompt = $function:prompt; function global:prompt { $out = @(& $global:__HerdrOriginalPrompt) -join ' '; $loc = $ExecutionContext.SessionState.Path.CurrentLocation; if ($loc.Provider.Name -eq 'FileSystem') { try { [Environment]::CurrentDirectory = $loc.ProviderPath } catch {}; $esc = [string][char]27; $out += $esc + ']9;9;' + $loc.ProviderPath + $esc + '\' }; $out } }";

/// Login flags appended when launching POSIX-style shells on Windows.
///
/// `portable-pty`'s default-program path resolves to `%ComSpec%` (cmd.exe) on
/// Windows and ignores the `SHELL` env override, and the Unix argv0-prefix
/// login convention does not exist there. A login shell therefore has to be
/// launched directly with the shell's own login flag. Only POSIX-style shells
/// that define one (the sh family, fish, and csh/tcsh) get it; Windows-native
/// shells such as cmd.exe and PowerShell have no login concept and launch
/// plain.
fn windows_login_shell_args(shell: &str) -> &'static [&'static str] {
    let name = shell
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(shell)
        .to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    match name {
        "sh" | "bash" | "zsh" | "ksh" | "dash" | "ash" | "mksh" | "fish" | "csh" | "tcsh" => {
            &["-l"]
        }
        _ => &[],
    }
}

fn pane_shell_command_builder_for_target(
    shell_config: PaneShellConfig<'_>,
    target: ShellLaunchTarget,
) -> io::Result<CommandBuilder> {
    let shell = pane_shell(shell_config.default_shell);
    // Unix login shells go through portable-pty's default-program builder so
    // they receive the login argv0 convention. Windows has no such convention
    // and the default-program builder would launch cmd.exe, so Windows login
    // shells are built directly below like every other direct-shell target.
    if shell_mode_uses_login_shell(shell_config.mode, target)
        && target != ShellLaunchTarget::Windows
    {
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("SHELL", resolve_shell_for_login_mode(&shell)?);
        return Ok(cmd);
    }

    let mut cmd = CommandBuilder::new(&shell);
    if shell_mode_uses_login_shell(shell_config.mode, target) {
        cmd.args(windows_login_shell_args(&shell));
    }
    if uses_windows_powershell_pane_shell_for_target(shell_config, target) {
        cmd.args([
            "-NoExit",
            "-Command",
            WINDOWS_POWERSHELL_SHELL_INTEGRATION_COMMAND,
        ]);
    }
    Ok(cmd)
}

fn pane_shell_command_builder(shell_config: PaneShellConfig<'_>) -> io::Result<CommandBuilder> {
    pane_shell_command_builder_for_target(shell_config, ShellLaunchTarget::current())
}

/// True when panes launch an interactive PowerShell directly on Windows.
/// Gates the prompt-based cwd reporting pipeline and the agent-exit shell
/// respawn recovery.
pub(crate) fn uses_windows_powershell_pane_shell(shell_config: PaneShellConfig<'_>) -> bool {
    uses_windows_powershell_pane_shell_for_target(shell_config, ShellLaunchTarget::current())
}

fn uses_windows_powershell_pane_shell_for_target(
    shell_config: PaneShellConfig<'_>,
    target: ShellLaunchTarget,
) -> bool {
    // Login mode no longer routes Windows through the default-program builder,
    // so login PowerShell panes are launched directly and can carry the same
    // prompt-based cwd reporting as non-login panes.
    target == ShellLaunchTarget::Windows
        && is_powershell_shell(&pane_shell(shell_config.default_shell))
}

fn is_powershell_shell(shell: &str) -> bool {
    // Split on both separators by hand: `Path::file_name` only treats `\` as
    // a separator on Windows hosts, and this predicate must evaluate Windows
    // shell paths correctly from tests on any host.
    let name = shell
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(shell)
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
    )
}

/// The Kitty graphics transports a pane's terminal accepts: inline data
/// only for output from another host (security review M1).
fn kitty_media(far_output: bool) -> crate::ghostty::KittyMedia {
    if far_output {
        crate::ghostty::KittyMedia::InlineOnly
    } else {
        crate::ghostty::KittyMedia::All
    }
}

fn usable_reported_cwd(cwd: std::path::PathBuf) -> Option<std::path::PathBuf> {
    (cwd.is_absolute() && cwd.is_dir()).then_some(cwd)
}

/// What a chunk of a pane's output asks of this host besides its screen.
struct OutputRequests {
    /// The folder the program reported (OSC 7).
    reported_cwd: Option<std::path::PathBuf>,
    /// Programmatic clipboard writes (OSC 52).
    clipboard_writes: Vec<Vec<u8>>,
}

/// Hands a pane's output requests to the server. Output from another host
/// (security review M1) sets no clipboard, and its folder is the far
/// host's: kept for the save only, never this Mac's cwd, the root of a git
/// lookup, the workspace's identity or the folder of the next local split.
fn publish_output_requests(
    pane_id: PaneId,
    far_output: bool,
    requests: OutputRequests,
    reported_cwd: &Arc<Mutex<Option<std::path::PathBuf>>>,
    persistence_cwd: &Arc<Mutex<Option<std::path::PathBuf>>>,
    events: &mpsc::Sender<AppEvent>,
) {
    let OutputRequests {
        reported_cwd: cwd,
        clipboard_writes,
    } = requests;
    if far_output {
        if let Some(cwd) = cwd.filter(|cwd| cwd.is_absolute()) {
            if let Ok(mut known) = persistence_cwd.lock() {
                *known = Some(cwd);
            }
        }
        if !clipboard_writes.is_empty() {
            tracing::debug!(
                pane = pane_id.raw(),
                writes = clipboard_writes.len(),
                "dropped clipboard writes from a program on another host"
            );
        }
        return;
    }
    if let Some(cwd) = cwd {
        publish_reported_cwd(pane_id, cwd, reported_cwd, events);
    }
    for content in clipboard_writes {
        if let Err(err) = events.try_send(AppEvent::ClipboardWrite {
            content,
            source_pane: Some(pane_id),
        }) {
            warn!(
                pane = pane_id.raw(),
                err = %err,
                "failed to send OSC 52 clipboard write"
            );
        }
    }
}

fn publish_terminal_bells(pane_id: PaneId, count: u16, events: &mpsc::Sender<AppEvent>) {
    if count == 0 {
        return;
    }
    if let Err(err) = events.try_send(AppEvent::TerminalBell { pane_id, count }) {
        warn!(
            pane = pane_id.raw(),
            count,
            err = %err,
            "failed to queue terminal bell"
        );
    }
}

fn publish_reported_cwd(
    pane_id: PaneId,
    cwd: std::path::PathBuf,
    reported_cwd: &Arc<Mutex<Option<std::path::PathBuf>>>,
    events: &mpsc::Sender<AppEvent>,
) {
    let Some(cwd) = usable_reported_cwd(cwd) else {
        return;
    };
    if let Ok(mut current) = reported_cwd.lock() {
        if current.as_ref() == Some(&cwd) {
            return;
        }
        *current = Some(cwd.clone());
    }
    if let Err(err) = events.try_send(AppEvent::TerminalCwdReported { pane_id, cwd }) {
        warn!(
            pane = pane_id.raw(),
            err = %err,
            "failed to send terminal cwd report"
        );
    }
}

impl PaneRuntime {
    /// Stops the pane and ends its program. `Some` names a herdr-core
    /// program core did not confirm ended (fork issue 347).
    pub fn shutdown(mut self) -> Option<UnendedCoreProgram> {
        if let Some(handle) = self.detect_handle.take() {
            handle.abort();
        }
        self.compression.abort();
        self.io.shutdown();
        let unended = self.io.terminate_session(
            self.pane_id,
            self.child_pid.load(Ordering::Acquire),
            self.child_wait_completed.as_deref(),
        );
        self.preserve_processes_on_drop = true;
        unended
    }

    /// Ends the program for the idle move (core-phase3 D9), keeping the
    /// pane's I/O; `Err` says why core did not confirm the end.
    pub fn end_program_for_move(&self) -> Result<(), UnconfirmedKill> {
        self.io.end_program_for_move(
            self.pane_id,
            self.child_pid.load(Ordering::Acquire),
            self.child_wait_completed.as_deref(),
        )
    }

    #[cfg(unix)]
    pub fn duplicate_handoff_fd(&self) -> std::io::Result<std::os::fd::RawFd> {
        self.io.duplicate_handoff_fd()
    }

    #[cfg(unix)]
    pub fn preserve_for_handoff(mut self) {
        if let Err(err) = self.io.release_after_commit() {
            warn!(
                pane = self.pane_id.raw(),
                err = %err,
                "failed to release PTY actor after handoff commit; dropping runtime will still close the actor handle"
            );
        }
        if let Some(handle) = self.detect_handle.take() {
            handle.abort();
        }
        self.compression.abort();
        self.preserve_processes_on_drop = true;
    }

    #[cfg(unix)]
    pub fn assume_handoff_ownership(&mut self) {
        self.preserve_processes_on_drop = false;
        self.io.set_keep_core_terminal(false);
    }

    #[cfg(unix)]
    pub fn set_handoff_reader_paused(&self, paused: bool) {
        if let Err(err) = self.io.set_handoff_paused(paused) {
            warn!(
                pane = self.pane_id.raw(),
                err = %err,
                paused,
                "failed to update PTY actor handoff pause state"
            );
        }
    }

    #[cfg(unix)]
    pub fn pause_handoff_reader(&self, timeout: std::time::Duration) -> std::io::Result<()> {
        self.io.begin_handoff(timeout)
    }

    #[cfg(unix)]
    pub fn handoff_runtime_state(
        &self,
        pane_id: u32,
    ) -> crate::handoff_runtime::HandoffRuntimeState {
        let child_pid = self.child_pid.load(Ordering::Acquire);
        let (rows, cols, cell_width_px, cell_height_px) = self.current_size.get();
        crate::handoff_runtime::HandoffRuntimeState {
            pane_id,
            child_pid,
            rows,
            cols,
            cell_width_px,
            cell_height_px,
            keyboard_protocol_flags: match self.keyboard_protocol() {
                crate::input::KeyboardProtocol::Legacy => 0,
                crate::input::KeyboardProtocol::Kitty { flags } => flags,
            },
            keyboard_protocol_ansi: self.terminal.kitty_keyboard_state_ansi(),
            input_state: self.input_state(),
            terminal_title: self.terminal_title(),
            initial_history_ansi: None,
            agent_state: None,
            // Filled in by the server from app-level terminal state; the pane
            // runtime does not know the detected agent.
            agent: None,
            hook_agent_state: None,
            unseen: false,
            pane_job: crate::platform::pane_job_link(child_pid),
            program_status: None,
        }
    }

    #[cfg(unix)]
    pub(crate) fn latest_program_status_report(&self) -> Option<terminal::ProgramStatusReport> {
        self.terminal.latest_program_status_report()
    }

    #[cfg(unix)]
    pub fn handoff_history_ansi(&self) -> Option<String> {
        if self.terminal.alternate_screen_active() {
            return None;
        }
        self.snapshot_history().map(|history| {
            let mut history = truncate_handoff_history(
                history,
                crate::server::handoff::MAX_REPLAY_BYTES_PER_PANE,
            );
            if !history.is_empty() {
                history.push_str(&self.terminal.handoff_cursor_tail());
            }
            history
        })
    }

    pub fn apply_host_terminal_theme(&self, theme: crate::terminal_theme::TerminalTheme) {
        self.terminal.apply_host_terminal_theme(theme);
    }

    pub fn apply_host_terminal_appearance(
        &self,
        appearance: Option<crate::terminal_theme::HostAppearance>,
    ) {
        self.io
            .write_terminal_response(|| self.terminal.apply_host_terminal_appearance(appearance));
    }

    // Runtime construction threads PTY geometry, host context, launch policy, and render hooks.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        shell_config: PaneShellConfig<'_>,
        launch_env: &PaneLaunchEnv,
        runtime: RuntimeChoice,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        Self::spawn_with_initial_history(
            pane_id,
            rows,
            cols,
            cwd,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            shell_config,
            launch_env,
            None,
            runtime,
            events,
            render_notify,
            render_dirty,
        )
    }

    /// A shell seeded with saved history: a restored pane's fresh program,
    /// on core when `runtime` says so (core-phase3 D8; a restored core pane
    /// whose program runs reattaches through `reattach_core` instead,
    /// core-backend D10).
    // Runtime construction needs to thread PTY size, environment, theme, and render hooks together.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn_with_initial_history(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        shell_config: PaneShellConfig<'_>,
        launch_env: &PaneLaunchEnv,
        initial_history_ansi: Option<&str>,
        runtime: RuntimeChoice,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        let windows_powershell_prompt_cwd_reporting =
            uses_windows_powershell_pane_shell(shell_config);
        let mut cmd = pane_shell_command_builder(shell_config)?;
        cmd.cwd(crate::platform::normalize_cwd_for_launch(&cwd));
        apply_pane_terminal_env(&mut cmd);
        apply_pane_launch_env(&mut cmd, launch_env);
        Self::spawn_command_builder(
            pane_id,
            rows,
            cols,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
            PaneLaunch::Command {
                cmd,
                spawn_error_message: "failed to spawn shell",
                runtime,
                #[cfg(unix)]
                machine: launch_env.machine_spawn(runtime_io::MachineProgram::Shell),
            },
            SpawnInitialState {
                detected_agent: None,
                history_ansi: initial_history_ansi,
                windows_powershell_prompt_cwd_reporting,
            },
            AgentDetection::Enabled,
        )
    }

    // Runtime construction needs to thread PTY size, environment, theme, and render hooks together.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_shell_command(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        command: &str,
        launch_env: &PaneLaunchEnv,
        agent_detection: AgentDetection,
        runtime: RuntimeChoice,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        let mut cmd = crate::platform::pane_custom_command_pty_builder(command);
        cmd.cwd(crate::platform::normalize_cwd_for_launch(&cwd));
        apply_pane_terminal_env(&mut cmd);
        apply_pane_launch_env(&mut cmd, launch_env);
        Self::spawn_command_builder(
            pane_id,
            rows,
            cols,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
            PaneLaunch::Command {
                cmd,
                spawn_error_message: "failed to spawn command pane",
                runtime,
                #[cfg(unix)]
                machine: launch_env
                    .machine_spawn(runtime_io::MachineProgram::Line(command.to_string())),
            },
            SpawnInitialState::default(),
            agent_detection,
        )
    }

    // Runtime construction needs to thread PTY size, environment, theme, render hooks, and detection policy together.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_argv_command(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        argv: &[String],
        launch_env: &PaneLaunchEnv,
        agent_detection: AgentDetection,
        runtime: RuntimeChoice,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        let Some((program, args)) = argv.split_first() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "argv must not be empty",
            ));
        };
        let mut cmd = CommandBuilder::new(program);
        for arg in args {
            cmd.arg(arg);
        }
        cmd.cwd(crate::platform::normalize_cwd_for_launch(&cwd));
        apply_pane_terminal_env(&mut cmd);
        apply_pane_launch_env(&mut cmd, launch_env);
        Self::spawn_command_builder(
            pane_id,
            rows,
            cols,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
            PaneLaunch::Command {
                cmd,
                spawn_error_message: "failed to spawn argv command pane",
                runtime,
                #[cfg(unix)]
                machine: launch_env.machine_spawn(runtime_io::MachineProgram::Argv(argv.to_vec())),
            },
            SpawnInitialState::default(),
            agent_detection,
        )
    }

    /// A pane on a program an earlier server left running in herdr-core
    /// (core-backend D10 "Arriving"). Its screen and scrollback come from
    /// core's first paint; nothing is typed into the program (roundtable R6).
    /// Fails, leaving the terminal alone, when it is not this pane's.
    #[cfg(unix)]
    // Runtime construction threads PTY geometry, host context and render hooks.
    #[allow(clippy::too_many_arguments)]
    pub fn reattach_core(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        link: CoreTerminalLink,
        public_pane_id: Option<String>,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        Self::spawn_command_builder(
            pane_id,
            rows,
            cols,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
            PaneLaunch::ReattachCore {
                link,
                public_pane_id,
            },
            SpawnInitialState::default(),
            AgentDetection::Enabled,
        )
    }

    /// A view server's pane (core-phase5 D6): attached to the far terminal
    /// `address` (`<machine>/t7`) at its far size, which the pane's grid
    /// keeps whatever its rect; no agent detection (the far herdr's status
    /// comes from core) and nothing that could end the far program.
    #[cfg(unix)]
    pub fn view_core(
        pane_id: PaneId,
        address: String,
        scrollback_limit_bytes: usize,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        let (rows, cols) = PaneIo::view_far_size(&address)?;
        let runtime = Self::spawn_command_builder(
            pane_id,
            rows,
            cols,
            scrollback_limit_bytes,
            crate::terminal_theme::TerminalTheme::default(),
            None,
            events,
            render_notify,
            render_dirty,
            PaneLaunch::ViewCore { address },
            SpawnInitialState::default(),
            AgentDetection::Disabled,
        )?;
        runtime.current_size.set((rows, cols, 0, 0));
        Ok(runtime)
    }

    /// A view server's pane: the far terminal's size (rows, cols), which its
    /// grid keeps (core-phase5 D6). `None` for every other pane.
    #[cfg(unix)]
    pub(crate) fn view_size(&self) -> Option<(u16, u16)> {
        self.io.view_size()
    }

    /// A view server's pane that cannot type (core's path takes no
    /// automatic input).
    #[cfg(unix)]
    pub(crate) fn view_read_only(&self) -> bool {
        self.io.view_read_only()
    }

    /// A view server's pane whose far address holds another terminal than
    /// the one it attached to (security review M3).
    #[cfg(unix)]
    pub(crate) fn view_replaced(&self) -> bool {
        self.io.view_replaced()
    }

    /// The far program a view server's pane is bound to (security review
    /// M3). `None` for every other pane.
    #[cfg(unix)]
    pub(crate) fn view_instance(&self) -> Option<crate::view::instance::FarInstance> {
        self.io.view_instance()
    }

    /// A view server's pane learned the far terminal's new size from core
    /// (core-phase5 D6, R8): its grid follows it, and the view echoes it
    /// once as RESIZE when it differs from the last one it sent.
    /// The far size is checked against the view's grid budget first, and an
    /// over-budget one leaves the pane as it was (security review M4); the
    /// RESIZE carries the far size, never the grid's minimum (2x4).
    #[cfg(unix)]
    pub(crate) fn follow_view_size(&self, rows: u16, cols: u16) -> bool {
        if !self.io.follow_far_size(rows, cols) {
            return false;
        }
        let (_, _, cell_width_px, cell_height_px) = self.current_size.get();
        self.resize_grid(rows, cols, cell_width_px, cell_height_px);
        true
    }

    /// The herdr-core terminal this pane shows, saved with the pane (D10).
    /// With the agent detection holds in it, so a save keeps both
    /// (security review M3, Sol H6).
    pub fn core_terminal(&self) -> Option<CoreTerminalLink> {
        let mut link = self.io.core_terminal()?;
        link.agent = self.agent_program.lock().ok().and_then(|agent| *agent);
        // A machine's folder, as its program last reported it (or as the
        // request or the saved link named it), goes with the link only.
        if link.machine().is_some() {
            link.machine_cwd = self.persistence_cwd.lock().ok().and_then(|cwd| cwd.clone());
        }
        Some(link)
    }

    /// The run of the core program this pane shows: its terminal's
    /// `herdr.launch` label and its pid (core-phase5 D7, #316). `None` for
    /// a pane not in herdr-core.
    pub(crate) fn core_run(&self) -> Option<CoreProgramRun> {
        self.io.core_run()
    }

    /// Whether core shows this pane's program live now as `check` names it,
    /// read on its current connection (core-phase5 D7, fork issue 317 M1).
    pub(crate) fn check_core_run(&self, check: CoreRunCheck<'_>) -> Result<(), String> {
        self.io.check_core_run(check)
    }

    /// A guarded close's end of this pane's program, before the pane
    /// leaves its layout (fork issues 317 M1 and 321): `Err` leaves the pane
    /// and its program as they were, or says core did not confirm the end.
    pub(crate) fn end_checked_core_program(
        &self,
        check: CoreRunCheck<'_>,
    ) -> Result<(), GuardedEndRefusal> {
        self.io.end_checked_core_program(
            self.pane_id,
            self.child_pid.load(Ordering::Acquire),
            self.child_wait_completed.as_deref(),
            check,
        )
    }

    /// The core machine this pane's program runs on, `None` on this Mac
    /// (core-phase5 D5).
    #[cfg(unix)]
    pub(crate) fn core_machine(&self) -> Option<&crate::core_machine::MachineName> {
        self.io.core_machine()
    }

    /// Whether a core pane's program outlives this runtime, for the next
    /// server (`herdr server restart`, a handoff not yet committed; D10). No
    /// effect on a PTY pane.
    pub fn set_keep_core_terminal(&self, keep: bool) {
        self.io.set_keep_core_terminal(keep);
    }

    /// Labels a core pane's terminal for the pane's public id now, as a
    /// move to another workspace changes it (fork issue 347). No effect on a
    /// PTY pane.
    pub fn relabel_core_pane_id(&self, public_pane_id: &str) {
        self.io.relabel_core_pane_id(public_pane_id);
    }

    /// Mirrors herdr's agent status into a core pane's terminal as OSC 7501
    /// (openspec/changes/core-status-mirror). No effect on a PTY pane.
    pub fn mirror_core_status(&self, record: CoreStatusRecord) {
        self.io.mirror_core_status(record);
    }

    #[cfg(unix)]
    pub fn from_handoff_fd(
        import: crate::handoff_runtime::ImportedHandoffRuntime,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        let crate::handoff_runtime::ImportedHandoffRuntime { master_fd, state } = import;
        let agent_seed = state.agent_seed();
        let crate::handoff_runtime::HandoffRuntimeState {
            pane_id,
            child_pid,
            rows,
            cols,
            cell_width_px,
            cell_height_px,
            keyboard_protocol_flags,
            keyboard_protocol_ansi,
            input_state,
            terminal_title,
            initial_history_ansi,
            agent_state: _,
            agent: _,
            hook_agent_state: _,
            unseen: _,
            pane_job,
            program_status,
        } = state;
        let pane_id = PaneId::from_raw(pane_id);
        use std::os::fd::FromRawFd;

        let master_fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(master_fd) };

        let (response_tx, _response_rx) = mpsc::channel::<Bytes>(1);
        let mut terminal = crate::ghostty::Terminal::new(cols, rows, scrollback_limit_bytes)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        terminal
            .resize(cols, rows, cell_width_px, cell_height_px)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        if crate::kitty_graphics::is_enabled() {
            terminal
                .enable_kitty_graphics()
                .map_err(|e| std::io::Error::other(e.to_string()))?;
        }
        let pane_terminal = GhosttyPaneTerminal::new(terminal, response_tx.clone())?;
        pane_terminal.apply_host_terminal_theme(host_terminal_theme);
        let _ = pane_terminal.apply_host_terminal_appearance(host_terminal_appearance);
        // A seeded title arrives without a PTY title-change event, so nothing
        // else registers this pane as a title source. Without this the value
        // sits in the runtime and never reaches app-level terminal state — and
        // so never the sidebar — until the child happens to re-emit OSC 0/2,
        // which an idle agent may not do for hours.
        let seeded_terminal_title = terminal_title.is_some();
        pane_terminal.seed_terminal_title(terminal_title);
        if seeded_terminal_title {
            render_dirty.request_terminal_title(pane_id);
        }
        if let Some(input_state) = input_state {
            pane_terminal.seed_handoff_input_state(input_state);
        }
        if let Some(ansi) = keyboard_protocol_ansi.as_deref() {
            pane_terminal.seed_keyboard_protocol_ansi(ansi);
        } else {
            pane_terminal.seed_keyboard_protocol_flags(keyboard_protocol_flags);
        }
        if let Some(ansi) = initial_history_ansi.as_deref() {
            pane_terminal.seed_history_ansi(ansi);
        }
        let terminal = Arc::new(PaneTerminal::new(pane_terminal));
        let compression = TerminalCompressionTask::spawn(pane_id, terminal.clone());
        let child_pid = Arc::new(AtomicU32::new(child_pid));
        let nested_agent_process_group_id = Arc::new(AtomicU32::new(0));
        let reported_cwd = Arc::new(Mutex::new(None));
        let cwd_process_exited = Arc::new(AtomicBool::new(false));
        let resolved_cwd: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
        let kitty_keyboard_flags = Arc::new(AtomicU16::new(keyboard_protocol_flags));
        let content_seq = Arc::new(AtomicU64::new(0));
        let content_write_lock = Arc::new(Mutex::new(()));
        let detection_content_seq = Arc::new(AtomicU64::new(0));
        let job_exit = pane_job.and_then(|link| {
            crate::platform::adopt_pane_job(link, child_pid.load(Ordering::Acquire))
        });
        let adopted_pid = child_pid.load(Ordering::Acquire);

        let io = {
            let terminal = terminal.clone();
            let response_writer = response_tx.clone();
            let render_notify = render_notify.clone();
            let render_dirty = render_dirty.clone();
            let content_seq = content_seq.clone();
            let content_write_lock = content_write_lock.clone();
            let detection_content_seq = detection_content_seq.clone();
            let child_pid = child_pid.clone();
            let read_events = events.clone();
            let reported_cwd = reported_cwd.clone();
            let compression_wake = compression.notifier();
            let rt = tokio::runtime::Handle::current();
            let delay_rt = rt.clone();
            let on_read = Box::new(move |bytes: &[u8]| {
                let _content_write_guard = match content_write_lock.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                content_seq.fetch_add(1, Ordering::AcqRel);
                let shell_pid = child_pid.load(Ordering::Acquire);
                let result =
                    terminal.process_pty_bytes(pane_id, shell_pid, bytes, &response_writer);
                content_seq.fetch_add(1, Ordering::Release);
                drop(_content_write_guard);
                compression_wake.wake();
                terminal.queue_program_status_reports(result.program_status_reports);
                publish_terminal_bells(pane_id, result.terminal_bells, &read_events);
                observe_detection_content_change(bytes, &detection_content_seq);
                let title_requested =
                    result.terminal_title_changed && render_dirty.request_terminal_title(pane_id);
                let render_requested = result.request_render && render_dirty.request_pty(pane_id);
                if title_requested || render_requested {
                    render_notify.notify_one();
                }
                if let Some(delay) = result.render_delay {
                    let render_notify = render_notify.clone();
                    let render_dirty = render_dirty.clone();
                    delay_rt.spawn(async move {
                        tokio::time::sleep(delay).await;
                        if render_dirty.request_pty(pane_id) {
                            render_notify.notify_one();
                        }
                    });
                }
                if let Some(cwd) = result.reported_cwd.clone() {
                    publish_reported_cwd(pane_id, cwd, &reported_cwd, &read_events);
                }
                for content in result.clipboard_writes {
                    if let Err(err) = read_events.try_send(AppEvent::ClipboardWrite {
                        content,
                        source_pane: Some(pane_id),
                    }) {
                        warn!(
                            pane = pane_id.raw(),
                            err = %err,
                            "failed to queue OSC 52 clipboard write"
                        );
                    }
                }
                PtyReadResult {
                    terminal_responses: result.terminal_responses,
                }
            });
            let exit_events = events.clone();
            let cwd_process_exited = cwd_process_exited.clone();
            let on_exit: Box<dyn FnOnce(crate::platform::ChildExitReason) + Send> =
                Box::new(move |exit_reason| {
                    cwd_process_exited.store(true, Ordering::Release);
                    // Imported handoff panes have no child wait handle, so their exit cause is
                    // unknowable (the backend reports `Handoff`). Checkpoint conservatively;
                    // normal autosave settles clean exits.
                    let _ = rt.block_on(exit_events.send(AppEvent::PaneDied {
                        pane_id,
                        exit_reason,
                    }));
                    debug!(pane = pane_id.raw(), "handoff PTY actor exiting");
                });
            PaneIo::adopt_handoff_fd(
                pane_id,
                master_fd,
                runtime_io::PaneIoSink {
                    on_read,
                    on_core_resize: Box::new(|_, _| {}),
                    on_exit,
                    on_core_unreachable: Box::new(|_| {}),
                },
                job_exit,
                adopted_pid,
            )?
        };

        let authority = if program_status.is_some() {
            DetectionAuthority::Program
        } else {
            DetectionAuthority::Process
        };
        let detection_authority = Arc::new(AtomicU8::new(authority as u8));
        let self_reported_agent_active = Arc::new(AtomicBool::new(program_status.is_some()));
        let managed_start_probe_window = Arc::new(Mutex::new(None));
        let agent_program = Arc::new(Mutex::new(None));
        let (detect_handle, detect_reset_notify, pending_release) = spawn_basic_detection_task(
            pane_id,
            child_pid.clone(),
            nested_agent_process_group_id.clone(),
            resolved_cwd.clone(),
            terminal.clone(),
            content_seq.clone(),
            detection_content_seq.clone(),
            detection_authority.clone(),
            self_reported_agent_active.clone(),
            managed_start_probe_window.clone(),
            agent_program.clone(),
            events,
            agent_seed,
        );
        let program = crate::platform::ProgramIdentity::of(
            child_pid.load(Ordering::Acquire),
            crate::platform::process_start,
        );

        Ok(Self {
            pane_id,
            terminal,
            io,
            current_size: GridSize::new((rows, cols, cell_width_px, cell_height_px)),
            child_pid,
            program,
            agent_program,
            nested_agent_process_group_id,
            reported_cwd,
            persistence_cwd: Arc::new(Mutex::new(None)),
            cwd_process_exited,
            resolved_cwd,
            child_wait_completed: None,
            kitty_keyboard_flags,
            content_seq,
            content_write_lock,
            detection_content_seq,
            detection_authority,
            self_reported_agent_active,
            managed_start_probe_window,
            detect_reset_notify,
            pending_release,
            preserve_processes_on_drop: true,
            compression,
            input: Arc::default(),
            detect_handle: Some(detect_handle),
        })
    }

    // Runtime construction needs to thread PTY size, environment, theme, render hooks, and detection policy together.
    #[allow(clippy::too_many_arguments)]
    fn spawn_command_builder(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
        launch: PaneLaunch,
        initial_state: SpawnInitialState<'_>,
        agent_detection: AgentDetection,
    ) -> std::io::Result<Self> {
        // A view server only shows the far side's programs (core-phase5 D6):
        // a split, a tab or a workspace made in a view starts nothing here.
        #[cfg(unix)]
        if let (Some(machine), PaneLaunch::Command { .. }) =
            (crate::view::viewed_machine(), &launch)
        {
            return Err(std::io::Error::other(format!(
                "this is a view of {machine}: it starts no program here; act in {machine}'s own herdr"
            )));
        }
        crate::logging::pane_spawn_started(pane_id.raw(), rows, cols, scrollback_limit_bytes);

        let (response_tx, _response_rx) = mpsc::channel::<Bytes>(1);
        let far_output = launch.far_output();
        let mut terminal = crate::ghostty::Terminal::new(cols, rows, scrollback_limit_bytes)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        if crate::kitty_graphics::is_enabled() {
            terminal
                .enable_kitty_graphics_with(kitty_media(far_output))
                .map_err(|e| std::io::Error::other(e.to_string()))?;
        }
        let pane_terminal = GhosttyPaneTerminal::new(terminal, response_tx.clone())?;
        pane_terminal.apply_host_terminal_theme(host_terminal_theme);
        let _ = pane_terminal.apply_host_terminal_appearance(host_terminal_appearance);
        pane_terminal.set_windows_powershell_prompt_cwd_reporting(
            initial_state.windows_powershell_prompt_cwd_reporting,
        );
        if let Some(ansi) = initial_state.history_ansi.filter(|ansi| !ansi.is_empty()) {
            pane_terminal.seed_history_ansi(ansi);
            // Core's first paint clears the screen, so the seeded lines on it
            // go to the scrollback first (core-phase3 D8, D9).
            let tries_core = match &launch {
                PaneLaunch::Command { runtime, .. } => runtime_io::starts_on_core(*runtime),
                #[cfg(unix)]
                PaneLaunch::ReattachCore { .. } | PaneLaunch::ViewCore { .. } => false,
            };
            if tries_core {
                pane_terminal.push_screen_into_history();
            }
        }
        let terminal = Arc::new(PaneTerminal::new(pane_terminal));
        let compression = TerminalCompressionTask::spawn(pane_id, terminal.clone());
        let kitty_keyboard_flags = Arc::new(AtomicU16::new(0));
        let content_write_lock = Arc::new(Mutex::new(()));

        // --- Child watcher task ---
        let child_pid = Arc::new(AtomicU32::new(0));
        #[cfg(unix)]
        let nested_agent_process_group_id = Arc::new(AtomicU32::new(0));
        let reported_cwd = Arc::new(Mutex::new(None));
        let persistence_cwd = Arc::new(Mutex::new(launch.far_cwd()));
        let resolved_cwd: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
        let child_wait_completed = Arc::new(AtomicBool::new(false));
        let content_seq = Arc::new(AtomicU64::new(0));
        let detection_content_seq = Arc::new(AtomicU64::new(0));
        let detection_authority = Arc::new(AtomicU8::new(DetectionAuthority::Process as u8));
        let self_reported_agent_active = Arc::new(AtomicBool::new(false));
        let managed_start_probe_window = Arc::new(Mutex::new(None));
        let on_exit: Box<dyn FnOnce(crate::platform::ChildExitReason) + Send> = {
            let events = events.clone();
            let rt = tokio::runtime::Handle::current();
            Box::new(move |exit_reason| {
                // PaneDied is critical and must not be dropped. A task awaits
                // the send, so a caller on a runtime worker (the PTY child
                // wait, upstream #6107) never blocks it and a caller on its
                // own thread needs no blocking-pool slot.
                rt.spawn(async move {
                    if let Err(e) = events
                        .send(AppEvent::PaneDied {
                            pane_id,
                            exit_reason,
                        })
                        .await
                    {
                        error!(pane = pane_id.raw(), err = %e, "failed to send PaneDied event");
                    }
                });
            })
        };

        let spawn_child_pid = Arc::clone(&child_pid);
        let agent_program = Arc::new(Mutex::new(None));
        let unavailable_events = events.clone();
        let current_size = GridSize::new((rows, cols, 0, 0));
        let unreachable_events = events.clone();
        let io = {
            let terminal = terminal.clone();
            let response_writer = response_tx.clone();
            let render_notify = render_notify.clone();
            let render_dirty = render_dirty.clone();
            let content_seq = content_seq.clone();
            let content_write_lock = content_write_lock.clone();
            let detection_content_seq = detection_content_seq.clone();
            let child_pid = child_pid.clone();
            let events = events.clone();
            let reported_cwd = reported_cwd.clone();
            let persistence_cwd = persistence_cwd.clone();
            let compression_wake = compression.notifier();
            let rt = tokio::runtime::Handle::current();
            // Fork issue 523: a size core sends in the stream resizes the
            // grid here, before the repaint that follows it is parsed.
            let on_core_resize: Box<dyn FnMut(u16, u16) + Send> = {
                let current_size = current_size.clone();
                let terminal = terminal.clone();
                let content_write_lock = content_write_lock.clone();
                let content_seq = content_seq.clone();
                let detection_content_seq = detection_content_seq.clone();
                let compression_wake = compression.notifier();
                let render_notify = render_notify.clone();
                let render_dirty = render_dirty.clone();
                let sized_events = events.clone();
                Box::new(move |rows, cols| {
                    let resizer = GridResizer {
                        size: &current_size,
                        terminal: &terminal,
                        content_write_lock: &content_write_lock,
                        content_seq: &content_seq,
                        detection_content_seq: &detection_content_seq,
                    };
                    let (rows, cols) = (rows.max(MIN_PANE_ROWS), cols.max(MIN_PANE_COLS));
                    // Core has the size: the terminal's answers are not sent.
                    if resizer
                        .update(|(_, _, width, height)| (rows, cols, width, height))
                        .is_none()
                    {
                        return;
                    }
                    compression_wake.wake();
                    if render_dirty.request_pty(pane_id) {
                        render_notify.notify_one();
                    }
                    let _ = sized_events.try_send(AppEvent::CoreGridSized { pane_id });
                })
            };
            let on_read = Box::new(move |bytes: &[u8]| {
                let _content_write_guard = match content_write_lock.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                content_seq.fetch_add(1, Ordering::AcqRel);
                let shell_pid = child_pid.load(Ordering::Acquire);
                let result =
                    terminal.process_pty_bytes(pane_id, shell_pid, bytes, &response_writer);
                content_seq.fetch_add(1, Ordering::Release);
                drop(_content_write_guard);
                compression_wake.wake();
                publish_terminal_bells(pane_id, result.terminal_bells, &events);
                if agent_detection == AgentDetection::Enabled {
                    terminal.queue_program_status_reports(result.program_status_reports);
                    observe_detection_content_change(bytes, &detection_content_seq);
                }
                let title_requested =
                    result.terminal_title_changed && render_dirty.request_terminal_title(pane_id);
                let render_requested = result.request_render && render_dirty.request_pty(pane_id);
                if title_requested || render_requested {
                    render_notify.notify_one();
                }
                if let Some(delay) = result.render_delay {
                    let render_notify = render_notify.clone();
                    let render_dirty = render_dirty.clone();
                    rt.spawn(async move {
                        tokio::time::sleep(delay).await;
                        if render_dirty.request_pty(pane_id) {
                            render_notify.notify_one();
                        }
                    });
                }
                publish_output_requests(
                    pane_id,
                    far_output,
                    OutputRequests {
                        reported_cwd: result.reported_cwd.clone(),
                        clipboard_writes: result.clipboard_writes,
                    },
                    &reported_cwd,
                    &persistence_cwd,
                    &events,
                );
                PtyReadResult {
                    terminal_responses: result.terminal_responses,
                }
            });
            let on_core_unreachable: Box<dyn FnMut(Option<u64>) + Send> = Box::new(move |since| {
                let _ =
                    unreachable_events.blocking_send(AppEvent::CoreUnreachable { pane_id, since });
            });
            let sink = runtime_io::PaneIoSink {
                on_read,
                on_core_resize,
                on_exit,
                on_core_unreachable,
            };
            match launch {
                PaneLaunch::Command {
                    cmd,
                    spawn_error_message,
                    runtime,
                    #[cfg(unix)]
                    machine,
                } => {
                    let spec = runtime_io::SpawnSpec {
                        rows,
                        cols,
                        command: cmd,
                        spawn_error_message,
                        #[cfg(unix)]
                        machine,
                    };
                    PaneIo::spawn_preferred(
                        pane_id,
                        runtime,
                        spec,
                        sink,
                        &spawn_child_pid,
                        child_wait_completed.clone(),
                        move |reason| {
                            let _ =
                                unavailable_events.try_send(AppEvent::CoreUnavailable { reason });
                        },
                    )?
                }
                #[cfg(unix)]
                PaneLaunch::ReattachCore {
                    link,
                    public_pane_id,
                } => PaneIo::reattach_core(
                    pane_id,
                    &link,
                    public_pane_id.as_deref(),
                    rows,
                    cols,
                    sink,
                    &spawn_child_pid,
                    child_wait_completed.clone(),
                )?,
                #[cfg(unix)]
                PaneLaunch::ViewCore { address } => PaneIo::view_core(
                    pane_id,
                    &address,
                    (rows, cols),
                    sink,
                    child_wait_completed.clone(),
                )?,
            }
        };
        if io.is_core_backed() {
            terminal.ignore_program_status();
        }
        if let Some(reason) = crate::platform::take_pane_jobs_unavailable() {
            let _ = events.try_send(AppEvent::PaneJobsUnavailable { reason });
        }

        // --- Detection task ---
        let (detect_handle, detect_reset_notify, pending_release) = if agent_detection
            == AgentDetection::Enabled
        {
            use crate::detect;
            use std::time::{Duration, Instant};

            const TICK_UNIDENTIFIED: Duration = Duration::from_millis(500);
            const TICK_IDENTIFIED: Duration = Duration::from_millis(300);
            const TICK_PENDING_RELEASE: Duration = Duration::from_millis(50);

            let child_pid = child_pid.clone();
            #[cfg(unix)]
            let nested_agent_process_group_id_for_task = nested_agent_process_group_id.clone();
            let terminal = terminal.clone();
            let state_events = events.clone();
            let text_content_seq = content_seq.clone();
            let detection_content_seq = detection_content_seq.clone();
            let detection_authority_for_task = detection_authority.clone();
            let self_reported_agent_active_for_task = self_reported_agent_active.clone();
            let managed_start_probe_window_for_task = managed_start_probe_window.clone();
            let render_notify = render_notify.clone();
            let render_dirty = render_dirty.clone();
            let detect_reset_notify = Arc::new(Notify::new());
            let detect_reset = detect_reset_notify.clone();
            let pending_release = Arc::new(Mutex::new(None));
            let pending_release_for_task = pending_release.clone();
            let resolved_cwd_for_task = resolved_cwd.clone();
            let agent_program_for_task = agent_program.clone();

            let handle = tokio::spawn(async move {
                let mut agent_presence =
                    AgentDetectionPresence::from_agent(initial_state.detected_agent);
                let mut state = AgentState::Idle;
                let mut last_visible_idle = initial_state.detected_agent.is_some();
                let mut last_process_check = Instant::now();
                #[cfg(windows)]
                let mut last_observation = (Instant::now(), Some(0));
                let mut last_foreground_pgid = None;
                let mut launch_read_for: Option<(Agent, Option<(Agent, u32)>)> = None;
                let mut claude_registry_next_read: Option<std::time::Instant> = None;
                #[cfg(unix)]
                let mut wrapped_shell_watch = WrappedShellWatch::default();
                let mut has_process_probe = false;
                let mut acquisition_started_at = None;
                let mut last_content_change_at = None;
                let mut pending_foreground_shell_clear = false;
                let mut foreground_shell_exit_reported = false;
                let mut release_was_active = false;
                let mut pending_restore_probe = initial_state.detected_agent.is_some();
                let mut last_visible_blocker = false;
                let mut last_visible_working = false;
                let mut last_background_work = false;
                let mut last_blocked_reason = None;
                let mut last_visible_signal_refresh = None;
                let mut last_detection_text = DetectionTextCache::default();
                let mut last_screen_scan_detection_content_seq = None;
                let mut agent_startup_grace_until = None;
                let mut pending_idle = PendingIdleConfirmation::default();
                let mut last_codex_prompt_ready = false;
                let mut last_background_count = u8::MAX;
                let mut last_self_reported_shell_check = None;
                let mut agent_job = AgentJobTracker::default();
                let mut last_agent_program = None;
                let mut last_resolved_cwd_refresh = None;

                tokio::time::sleep(Duration::from_millis(50)).await;

                loop {
                    let now_for_tick = Instant::now();
                    let tick = if active_pending_release(&pending_release_for_task, now_for_tick)
                        .is_some()
                        || terminal.has_transient_default_color_override()
                    {
                        TICK_PENDING_RELEASE
                    } else if pending_idle.active() {
                        AGENT_PENDING_IDLE_RECHECK
                    } else if agent_presence.current_agent().is_none() {
                        TICK_UNIDENTIFIED
                    } else {
                        TICK_IDENTIFIED
                    };
                    if wait_for_detection_reset(
                        tick,
                        &detect_reset,
                        &terminal,
                        &state_events,
                        pane_id,
                    )
                    .await
                    {
                        publish_codex_prompt_observation(
                            &state_events,
                            pane_id,
                            Some(Agent::Codex),
                            "",
                            None,
                            false,
                            &mut last_codex_prompt_ready,
                        )
                        .await;
                        agent_presence = AgentDetectionPresence::from_agent(None);
                        state = AgentState::Unknown;
                        last_visible_idle = false;
                        last_foreground_pgid = None;
                        #[cfg(unix)]
                        wrapped_shell_watch.clear();
                        has_process_probe = false;
                        acquisition_started_at = None;
                        last_content_change_at = None;
                        pending_foreground_shell_clear = false;
                        foreground_shell_exit_reported = false;
                        release_was_active = false;
                        pending_restore_probe = false;
                        last_visible_blocker = false;
                        last_visible_working = false;
                        last_background_work = false;
                        last_blocked_reason = None;
                        last_visible_signal_refresh = None;
                        last_detection_text.clear();
                        last_screen_scan_detection_content_seq = None;
                        agent_startup_grace_until = None;
                        pending_idle.clear();
                        agent_job = AgentJobTracker::default();
                    }

                    let now = Instant::now();
                    let suppressed_agent = active_pending_release(&pending_release_for_task, now);
                    if suppressed_agent.is_none() && release_was_active {
                        has_process_probe = false;
                        acquisition_started_at = None;
                        last_content_change_at = None;
                    }
                    release_was_active = suppressed_agent.is_some();
                    let pid = child_pid.load(Ordering::Acquire);
                    refresh_resolved_cwd_now(
                        pid,
                        &resolved_cwd_for_task,
                        &mut last_resolved_cwd_refresh,
                        now,
                    );
                    let mut agent = agent_presence.current_agent();
                    let authority = detection_authority_for_task.load(Ordering::Acquire);
                    report_self_reported_agent_shell_return(
                        &self_reported_agent_active_for_task,
                        pid,
                        now,
                        &mut last_self_reported_shell_check,
                        &state_events,
                        pane_id,
                    )
                    .await;
                    // Keep theme restoration running even when the program owns detection.
                    #[allow(clippy::collapsible_if)]
                    if pid > 0 && terminal.maybe_restore_host_terminal_theme(pane_id, pid) {
                        if render_dirty.request_pty(pane_id) {
                            render_notify.notify_one();
                        }
                    }
                    if authority == DetectionAuthority::Program as u8 {
                        continue;
                    }
                    let lifecycle_authority_active = authority == DetectionAuthority::Hook as u8;
                    let process_probe_input = ProcessProbeInput {
                        current_agent: agent,
                        suppressed_agent,
                        foreground_pgid: last_foreground_pgid,
                        last_foreground_pgid,
                        has_process_probe,
                        acquisition_age: probe_acquisition_age(
                            now,
                            managed_start_probe_until(&managed_start_probe_window_for_task),
                            acquisition_started_at.map(|started| now.duration_since(started)),
                        ),
                        pending_foreground_shell_clear,
                        pending_restore_probe,
                        elapsed_since_process_check: now.duration_since(last_process_check),
                    };
                    #[cfg(windows)]
                    let content_seq = detection_content_seq.load(Ordering::Relaxed);
                    #[cfg(windows)]
                    let last_content_seq = last_observation.1;
                    #[cfg(windows)]
                    let foreground_observation_due = should_observe_foreground_process_group(
                        lifecycle_authority_active,
                        last_content_seq != Some(content_seq)
                            && (last_content_seq.is_some()
                                || now.duration_since(last_observation.0) >= TICK_IDENTIFIED),
                        now.duration_since(last_observation.0),
                        process_probe_input,
                    );
                    #[cfg(not(windows))]
                    let foreground_observation_due = true;
                    let foreground_pgid = match (pid, foreground_observation_due) {
                        (0, _) => None,
                        (_, true) => detect::foreground_process_group_id(pid),
                        _ => last_foreground_pgid,
                    };
                    #[cfg(windows)]
                    if pid > 0 && foreground_observation_due {
                        let retry =
                            last_content_seq.is_some() && last_content_seq != Some(content_seq);
                        last_observation = (now, (!retry).then_some(content_seq));
                    }
                    #[cfg(unix)]
                    let wrapped_shell_changed =
                        pid > 0 && wrapped_shell_watch.poll(detect::foreground_process_group_id);
                    #[cfg(not(unix))]
                    let wrapped_shell_changed = false;
                    let process_group_changed =
                        foreground_group_changed(foreground_pgid, last_foreground_pgid)
                            || wrapped_shell_changed;
                    let should_check_process = pid > 0 && {
                        let process_probe_input = ProcessProbeInput {
                            foreground_pgid,
                            ..process_probe_input
                        };
                        wrapped_shell_changed
                            || should_check_foreground_process(
                                lifecycle_authority_active,
                                agent_job.in_background(),
                                process_probe_input,
                            )
                    };

                    let mut agent_changed = false;
                    if should_check_process {
                        last_process_check = now;
                        let had_process_probe = has_process_probe;
                        has_process_probe = true;
                        if pid > 0 {
                            let probe = probe_foreground_process(pid, foreground_pgid);
                            #[cfg(unix)]
                            publish_nested_agent_process_group(
                                &nested_agent_process_group_id_for_task,
                                &probe,
                            );
                            #[cfg(unix)]
                            wrapped_shell_watch.observe(probe.wrapped_shell);
                            let probed_agent_process_group = probe.agent_process_group();
                            let process_name = probe.process_name;
                            let process_group_id = probe.process_group_id;
                            let tracked_process_group_id = process_group_for_change_tracking(
                                foreground_pgid,
                                process_group_id,
                            );
                            let foreground_is_pane_shell = probe.foreground_is_pane_shell;
                            let mut new_agent = probe.agent;

                            if let Some(suppressed_agent) = suppressed_agent {
                                if new_agent == Some(suppressed_agent) {
                                    new_agent = None;
                                } else if let Ok(mut pending_release) =
                                    pending_release_for_task.lock()
                                {
                                    *pending_release = None;
                                }
                            }

                            let previous_agent = agent_presence.current_agent();
                            let (foreground_action, changed) = observe_foreground_agent(
                                &mut agent_presence,
                                &mut agent_job,
                                &mut pending_foreground_shell_clear,
                                &mut foreground_shell_exit_reported,
                                ForegroundAgentObservation {
                                    shell_pid: pid,
                                    agent: new_agent,
                                    agent_pid: new_agent.and(probe.agent_pid),
                                    process_group_id,
                                    foreground_is_pane_shell,
                                },
                                &PlatformAgentProcesses,
                                pane_id,
                            );
                            publish_agent_program(
                                &agent_program_for_task,
                                &mut last_agent_program,
                                &agent_job,
                            );
                            last_foreground_pgid = tracked_process_group_id;
                            if new_agent.is_some() {
                                acquisition_started_at = None;
                                last_content_change_at = None;
                            } else if agent_presence.current_agent().is_none()
                                && had_process_probe
                                && process_group_changed
                            {
                                acquisition_started_at = Some(now);
                            }
                            pending_restore_probe = false;
                            if changed {
                                agent = agent_presence.current_agent();
                                if agent != previous_agent
                                    || foreground_action
                                        == ForegroundShellAgentAction::ReportReplacementProcess
                                {
                                    pending_idle.clear();
                                    last_codex_prompt_ready = false;
                                    last_background_count = u8::MAX;
                                    last_screen_scan_detection_content_seq = None;
                                    // A replacement agent must not inherit OSC
                                    // evidence from the previous process; a first
                                    // acquisition keeps the evidence its own
                                    // process already emitted.
                                    clear_osc_evidence_for_agent_transition(
                                        &terminal,
                                        previous_agent,
                                    );
                                    if let Some(agent) = agent {
                                        agent_startup_grace_until =
                                            Some(now + AGENT_STARTUP_GRACE_WINDOW);
                                        state = AgentState::Unknown;
                                        last_visible_idle = false;
                                        last_visible_blocker = false;
                                        last_visible_working = false;
                                        last_blocked_reason = None;
                                        last_visible_signal_refresh = None;
                                        publish_agent_process_detected_event(
                                            state_events.clone(),
                                            pane_id,
                                            agent,
                                            now,
                                            foreground_action == ForegroundShellAgentAction::ReportReplacementProcess,
                                        )
                                        .await;
                                    } else {
                                        agent_startup_grace_until = None;
                                    }
                                }
                                if let Some(process_name) = process_name {
                                    info!(
                                        pane = pane_id.raw(),
                                        previous_agent = ?previous_agent,
                                        ?agent,
                                        process = %process_name,
                                        pgid = ?process_group_id,
                                        "agent changed"
                                    );
                                } else {
                                    info!(
                                        pane = pane_id.raw(),
                                        previous_agent = ?previous_agent,
                                        ?agent,
                                        pgid = ?process_group_id,
                                        "agent changed"
                                    );
                                }
                                agent_changed = true;
                            }
                            let agent_process_group = new_agent.and(probed_agent_process_group);
                            publish_agent_launch_once(
                                &state_events,
                                pane_id,
                                pid,
                                new_agent.filter(|probed| agent == Some(*probed)),
                                agent_process_group,
                                &mut launch_read_for,
                            )
                            .await;
                        }
                    }

                    publish_claude_registry_session(
                        &state_events,
                        pane_id,
                        pid,
                        agent,
                        now,
                        &mut claude_registry_next_read,
                    )
                    .await;

                    let process_exited = pending_foreground_shell_clear
                        && agent.is_some()
                        && !foreground_shell_exit_reported;

                    // The visible screen belongs to another job while the agent
                    // waits in the background, so it says nothing about its state.
                    if (lifecycle_authority_active || agent_job.in_background()) && !process_exited
                    {
                        pending_idle.clear();
                        continue;
                    }

                    if let Some(until) = agent_startup_grace_until {
                        if process_exited {
                            agent_startup_grace_until = None;
                            last_screen_scan_detection_content_seq = None;
                            pending_idle.clear();
                        } else {
                            if now < until {
                                pending_idle.clear();
                                continue;
                            }
                            agent_startup_grace_until = None;
                            pending_idle.clear();
                            continue;
                        }
                    }

                    let current_detection_content_seq = if agent.is_some() {
                        Some(detection_content_seq.load(Ordering::Relaxed))
                    } else {
                        None
                    };
                    match decide_detection_screen_read(DetectionScreenReadInput {
                        state,
                        agent,
                        pending_idle_active: pending_idle.active(),
                        agent_changed,
                        process_exited,
                        current_detection_content_seq,
                        last_screen_scan_detection_content_seq,
                    }) {
                        DetectionScreenReadDecision::Read => {}
                        DetectionScreenReadDecision::Skip => continue,
                    }

                    let content_changed =
                        last_detection_text.refresh(agent, &text_content_seq, || {
                            terminal.detection_text_for_cache()
                        });
                    let content = &last_detection_text.text;
                    last_screen_scan_detection_content_seq = current_detection_content_seq;
                    let osc_title = terminal.agent_osc_title();
                    let osc_progress = terminal.agent_osc_progress();
                    let osc_status = terminal.agent_osc_status();
                    let screen_detection = detection_update_for_publish_with_osc(
                        agent,
                        content,
                        &osc_title,
                        &osc_progress,
                        &osc_status,
                        process_exited,
                    );
                    publish_codex_prompt_observation(
                        &state_events,
                        pane_id,
                        agent,
                        content,
                        screen_detection.as_ref(),
                        process_exited,
                        &mut last_codex_prompt_ready,
                    )
                    .await;
                    publish_background_count_observation(
                        &state_events,
                        pane_id,
                        agent,
                        content,
                        process_exited,
                        &mut last_background_count,
                    )
                    .await;
                    let Some(screen_detection) = screen_detection else {
                        pending_idle.clear();
                        continue;
                    };
                    sync_content_change_acquisition(
                        agent_presence.current_agent(),
                        suppressed_agent,
                        process_group_changed,
                        content_changed,
                        now,
                        &mut acquisition_started_at,
                        &mut last_content_change_at,
                    );
                    match decide_screen_detection_publish(
                        ScreenDetectionPublishInput {
                            screen_detection,
                            current_state: state,
                            last_visible_idle,
                            last_visible_blocker,
                            last_visible_working,
                            last_background_work,
                            last_blocked_reason,
                            last_visible_signal_refresh,
                            process_exited,
                            agent_changed,
                            now,
                        },
                        &mut pending_idle,
                    ) {
                        DetectionPublishDecision::NoPublish => {}
                        DetectionPublishDecision::Publish {
                            state: new_state,
                            visible_idle,
                            visible_blocker,
                            visible_working,
                            background_work,
                            blocked_reason,
                            process_exited: publish_process_exited,
                        } => {
                            terminal.publish_detected_verdict(terminal::DetectedVerdict {
                                published: true,
                                agent,
                                blocked: new_state == AgentState::Blocked || visible_blocker,
                            });
                            apply_agent_detection_publish_update(
                                state_events.clone(),
                                pane_id,
                                agent,
                                AgentDetectionPublishUpdate {
                                    state: new_state,
                                    visible_idle,
                                    visible_blocker,
                                    visible_working,
                                    background_work,
                                    blocked_reason,
                                    process_exited: publish_process_exited,
                                },
                                now,
                                &mut state,
                                DetectionPublishTrackers {
                                    last_visible_idle: &mut last_visible_idle,
                                    last_visible_blocker: &mut last_visible_blocker,
                                    last_visible_working: &mut last_visible_working,
                                    last_background_work: &mut last_background_work,
                                    last_blocked_reason: &mut last_blocked_reason,
                                    last_visible_signal_refresh: &mut last_visible_signal_refresh,
                                },
                                &mut foreground_shell_exit_reported,
                            )
                            .await;
                        }
                    }
                }
            });
            (
                Some(handle.abort_handle()),
                detect_reset_notify,
                pending_release,
            )
        } else {
            (None, Arc::new(Notify::new()), Arc::new(Mutex::new(None)))
        };

        let program = crate::platform::ProgramIdentity::of(
            child_pid.load(Ordering::Acquire),
            crate::platform::process_start,
        );
        Ok(Self {
            pane_id,
            terminal,
            io,
            current_size,
            child_pid,
            program,
            agent_program,
            #[cfg(unix)]
            nested_agent_process_group_id,
            reported_cwd,
            persistence_cwd,
            cwd_process_exited: child_wait_completed.clone(),
            resolved_cwd,
            child_wait_completed: Some(child_wait_completed),
            kitty_keyboard_flags,
            content_seq,
            content_write_lock,
            detection_content_seq,
            detection_authority,
            self_reported_agent_active,
            managed_start_probe_window,
            detect_reset_notify,
            pending_release,
            preserve_processes_on_drop: false,
            compression,
            input: Arc::default(),
            detect_handle,
        })
    }

    pub fn begin_graceful_release(&self, agent: Agent) {
        if let Ok(mut pending_release) = self.pending_release.lock() {
            *pending_release = Some(PendingAgentRelease {
                agent,
                until: std::time::Instant::now() + RELEASE_REACQUIRE_SUPPRESSION,
            });
        }
        self.detect_reset_notify.notify_one();
    }

    pub fn reset_agent_detection(&self) {
        self.detect_reset_notify.notify_one();
    }

    #[cfg(test)]
    pub(crate) fn agent_detection_reset_notify_for_test(&self) -> Arc<Notify> {
        self.detect_reset_notify.clone()
    }

    pub(crate) fn set_self_reported_agent_active(&self, active: bool) {
        self.self_reported_agent_active
            .store(active, Ordering::Release);
    }

    /// Probe an identified agent at the fast cadence until `until` (a managed `agent start` settling).
    pub fn probe_fast_until(&self, until: std::time::Instant) {
        if let Ok(mut window) = self.managed_start_probe_window.lock() {
            *window = Some(until);
        }
    }

    pub(crate) fn set_detection_authority(&self, authority: DetectionAuthority) {
        let previous = self
            .detection_authority
            .swap(authority as u8, Ordering::AcqRel);
        if previous != authority as u8
            && (authority == DetectionAuthority::Hook
                || previous == DetectionAuthority::Program as u8)
        {
            self.detect_reset_notify.notify_one();
        }
    }

    pub(crate) fn accept_reported_shell_return(&self, observed_at: std::time::Instant) -> bool {
        self.terminal.accept_reported_shell_return(observed_at)
    }

    pub(crate) fn current_size(&self) -> (u16, u16) {
        let (rows, cols, _, _) = self.current_size.get();
        (rows, cols)
    }

    pub(crate) fn content_seq(&self) -> u64 {
        self.content_seq.load(Ordering::Acquire)
    }

    /// Resize if the dimensions actually changed. A view server's pane keeps
    /// the far terminal's size whatever its rect (core-phase5 D6): the pane
    /// draws that grid cropped or padded, and never resizes the far side.
    pub fn resize(&self, rows: u16, cols: u16, cell_width_px: u32, cell_height_px: u32) {
        #[cfg(unix)]
        let (rows, cols) = self.io.view_size().unwrap_or((rows, cols));
        #[cfg(unix)]
        if let Some(core) = self.io.sizes_in_stream() {
            // A new cell size moves no text, so the grid takes it at once.
            // Core answers the program for it.
            let cell = (cell_width_px, cell_height_px);
            let new_cell = self
                .grid_resizer()
                .update(|(rows, cols, _, _)| (rows, cols, cell.0, cell.1))
                .is_some();
            core.ask_size(
                rows.max(MIN_PANE_ROWS),
                cols.max(MIN_PANE_COLS),
                cell,
                new_cell,
            );
            return;
        }
        // A core pane another viewer sized keeps that size while herdr's rect
        // is unchanged (rex-viewer D3).
        #[cfg(unix)]
        let (rows, cols) = self
            .io
            .grid_size_for_rect(rows.max(MIN_PANE_ROWS), cols.max(MIN_PANE_COLS));
        self.resize_grid(rows, cols, cell_width_px, cell_height_px);
    }

    /// Core reported typing through another viewer of this core pane
    /// (rex-viewer D7).
    #[cfg(unix)]
    pub(crate) fn note_viewer_input(&self, draft: bool, at_ms: u64, draft_len: Option<u32>) {
        self.io.note_viewer_input(draft, at_ms, draft_len);
    }

    /// Whether a typed send to this core pane may go now, given the draft a
    /// person left in it through another viewer (rex-viewer D7). Asked once
    /// per send.
    #[cfg(unix)]
    pub(crate) fn viewer_draft(&self) -> ViewerDraft {
        self.io.viewer_draft()
    }

    /// A core pane learned that another viewer (a Rex block running
    /// `hc attach`, say) sized its terminal: the grid follows, so detection
    /// and `pane read` see the screen the program draws, and nothing is sent
    /// back (rex-viewer D3). Herdr sizes the terminal again when its own rect
    /// changes. False for a view, a PTY pane or a size over the grid budget.
    #[cfg(unix)]
    pub(crate) fn follow_core_size(&self, rows: u16, cols: u16) -> bool {
        let Some((rows, cols)) = self.io.follow_core_size(rows, cols) else {
            return false;
        };
        let (_, _, cell_width_px, cell_height_px) = self.current_size.get();
        self.resize_grid_to(rows, cols, cell_width_px, cell_height_px, false);
        true
    }

    fn resize_grid(&self, rows: u16, cols: u16, cell_width_px: u32, cell_height_px: u32) {
        self.resize_grid_to(rows, cols, cell_width_px, cell_height_px, true);
    }

    fn grid_resizer(&self) -> GridResizer<'_> {
        GridResizer {
            size: &self.current_size,
            terminal: &self.terminal,
            content_write_lock: &self.content_write_lock,
            content_seq: &self.content_seq,
            detection_content_seq: &self.detection_content_seq,
        }
    }

    /// `tell_io` false keeps the size off the runtime: core already has it.
    fn resize_grid_to(
        &self,
        rows: u16,
        cols: u16,
        cell_width_px: u32,
        cell_height_px: u32,
        tell_io: bool,
    ) {
        let rows = rows.max(MIN_PANE_ROWS);
        let cols = cols.max(MIN_PANE_COLS);
        let Some(terminal_responses) =
            self.grid_resizer()
                .resize((rows, cols, cell_width_px, cell_height_px))
        else {
            return;
        };
        self.compression.wake();
        if tell_io {
            self.io.resize(
                rows,
                cols,
                cell_width_px,
                cell_height_px,
                terminal_responses,
            );
        }
    }

    #[cfg(unix)]
    pub fn nudge_child_redraw_after_handoff(&self) {
        let (rows, cols, cell_width_px, cell_height_px) = self.current_size.get();
        self.io
            .nudge_child_redraw_after_handoff(rows, cols, cell_width_px, cell_height_px);
    }

    /// Makes the program redraw at herdr's size, on request (fork issue
    /// 522): a core terminal another viewer sized takes herdr's size back
    /// first, then the terminal shrinks by a row and returns, so the program
    /// repaints for the SIGWINCH. Nothing is typed into the pane.
    #[cfg(unix)]
    pub fn redraw_child(&self) {
        self.take_back_own_size();
        let (rows, cols, cell_width_px, cell_height_px) = self.current_size.get();
        self.io
            .nudge_child_redraw(rows, cols, cell_width_px, cell_height_px);
    }

    /// Force the next detection tick to re-read the screen even when the
    /// idle-scan throttle would skip it (used by the post-handoff sweep).
    #[cfg(unix)]
    pub fn force_detection_rescan(&self) {
        mark_detection_content_changed(&self.detection_content_seq);
    }

    /// Scroll up by N lines (into scrollback history).
    pub fn scroll_up(&self, lines: usize) {
        self.terminal.scroll_up(lines);
        self.compression.wake();
    }

    /// Scroll down by N lines (toward live output).
    pub fn scroll_down(&self, lines: usize) {
        self.terminal.scroll_down(lines);
        self.compression.wake();
    }

    pub fn clear_screen(&self) -> Result<(), String> {
        let guard = match self.content_write_lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        self.content_seq.fetch_add(1, Ordering::AcqRel);
        let result = self.terminal.clear_screen();
        self.content_seq.fetch_add(1, Ordering::Release);
        drop(guard);
        self.compression.wake();
        mark_detection_content_changed(&self.detection_content_seq);
        result
    }

    /// Reset scroll to live view (offset = 0).
    pub fn scroll_reset(&self) {
        self.terminal.scroll_reset();
        self.compression.wake();
        self.compression.wake();
    }

    /// Purge the pane's saved scrollback (tmux `clear-history` semantics),
    /// leaving the visible screen and running process untouched.
    pub fn clear_scrollback(&self) {
        // Announced like any other terminal writer, so cached detection text
        // is not reused across the purge.
        let guard = match self.content_write_lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        self.content_seq.fetch_add(1, Ordering::AcqRel);
        self.terminal.clear_scrollback();
        self.content_seq.fetch_add(1, Ordering::Release);
        drop(guard);
        self.compression.wake();
        mark_detection_content_changed(&self.detection_content_seq);
    }

    /// Set scrollback offset measured from the live bottom of the terminal.
    pub fn set_scroll_offset_from_bottom(&self, lines: usize) {
        self.terminal.set_scroll_offset_from_bottom(lines);
        self.compression.wake();
    }

    pub fn scroll_metrics(&self) -> Option<ScrollMetrics> {
        self.terminal.scroll_metrics()
    }

    pub(crate) fn search_text_window(
        &self,
        query: &str,
        case_sensitive: bool,
        direction: crate::pane::TerminalSearchDirection,
        cursor: crate::pane::TerminalTextPoint,
        previous: Option<(
            crate::pane::TerminalTextPoint,
            crate::pane::TerminalTextPoint,
        )>,
        limit: usize,
    ) -> crate::pane::TerminalSearchWindow {
        let result = self.terminal.search_text_window(
            query,
            case_sensitive,
            direction,
            cursor,
            previous,
            limit,
        );
        self.compression.wake();
        result
    }

    pub(crate) fn word_motion_target(
        &self,
        row: u32,
        col: u16,
        motion: crate::pane::TerminalWordMotion,
    ) -> Option<crate::pane::TerminalTextPoint> {
        let result = self.terminal.word_motion_target(row, col, motion);
        self.compression.wake();
        result
    }

    pub(crate) fn terminal_dimensions(&self) -> Option<(u16, u16)> {
        self.terminal.dimensions()
    }

    pub(crate) fn paragraph_motion_target(
        &self,
        row: u32,
        direction: i8,
    ) -> Option<crate::pane::TerminalTextPoint> {
        let result = self.terminal.paragraph_motion_target(row, direction);
        self.compression.wake();
        result
    }

    #[cfg(unix)]
    pub fn input_state(&self) -> Option<InputState> {
        self.terminal.input_state()
    }

    pub fn bracketed_paste_enabled(&self) -> bool {
        self.terminal.bracketed_paste_enabled()
    }

    pub fn focus_reporting_enabled(&self) -> bool {
        self.terminal.focus_reporting_enabled()
    }

    pub fn mouse_reporting_enabled(&self) -> bool {
        self.terminal.mouse_reporting_enabled()
    }

    pub fn sgr_pixel_mouse_enabled(&self) -> bool {
        self.terminal.sgr_pixel_mouse_enabled()
    }

    pub fn plain_page_keys_use_host_scrollback(&self) -> Option<bool> {
        self.terminal.plain_page_keys_use_host_scrollback()
    }

    pub fn alternate_screen_active(&self) -> bool {
        self.terminal.alternate_screen_active()
    }

    pub fn input_line_empty(&self) -> Option<bool> {
        self.terminal.input_line_empty()
    }

    pub fn cursor_state(&self, area: Rect, show_cursor: bool) -> Option<TerminalCursorState> {
        if !show_cursor {
            return None;
        }
        let cursor = self.terminal.cursor_state()?;
        if cursor.x >= area.width || cursor.y >= area.height {
            return None;
        }
        Some(TerminalCursorState {
            x: area.x + cursor.x,
            y: area.y + cursor.y,
            visible: cursor.visible,
            shape: cursor.shape,
        })
    }

    pub fn synchronized_output_active(&self) -> bool {
        self.terminal.synchronized_output_active()
    }

    pub(crate) fn synchronized_output_state(&self) -> (bool, u64) {
        self.terminal.synchronized_output_state()
    }

    pub fn visible_text(&self) -> String {
        self.terminal.visible_text()
    }

    pub fn visible_ansi(&self) -> String {
        self.terminal.visible_ansi()
    }

    pub fn detection_text(&self) -> String {
        self.terminal.detection_text()
    }

    pub fn detection_ansi(&self) -> String {
        self.terminal.detection_ansi()
    }

    pub fn terminal_title(&self) -> Option<String> {
        self.terminal.terminal_title()
    }

    pub fn agent_osc_title(&self) -> String {
        self.terminal.agent_osc_title()
    }

    pub fn agent_osc_progress(&self) -> String {
        self.terminal.agent_osc_progress()
    }

    pub fn agent_osc_status(&self) -> String {
        self.terminal.agent_osc_status()
    }

    pub(crate) fn recent_text_snapshot(&self, lines: usize) -> TerminalReadSnapshot {
        let result = self.terminal.recent_text_snapshot(lines);
        self.compression.wake();
        result
    }

    pub(crate) fn recent_ansi_snapshot(&self, lines: usize) -> TerminalReadSnapshot {
        let result = self.terminal.recent_ansi_snapshot(lines);
        self.compression.wake();
        result
    }

    pub(crate) fn recent_unwrapped_text_snapshot(&self, lines: usize) -> TerminalReadSnapshot {
        let result = self.terminal.recent_unwrapped_text_snapshot(lines);
        self.compression.wake();
        result
    }

    pub fn recent_unwrapped_ansi(&self, lines: usize) -> String {
        let result = self.terminal.recent_unwrapped_ansi(lines);
        self.compression.wake();
        result
    }

    pub(crate) fn recent_unwrapped_ansi_snapshot(&self, lines: usize) -> TerminalReadSnapshot {
        let result = self.terminal.recent_unwrapped_ansi_snapshot(lines);
        self.compression.wake();
        result
    }

    pub fn snapshot_history(&self) -> Option<String> {
        let ansi = self.recent_unwrapped_ansi(usize::MAX);
        (!ansi.trim().is_empty()).then_some(ansi)
    }

    pub fn extract_selection(&self, selection: &crate::selection::Selection) -> Option<String> {
        let result = self.terminal.extract_selection(selection);
        self.compression.wake();
        result
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, show_cursor: bool) {
        self.terminal.render(frame, area, show_cursor);
    }

    pub(crate) fn collect_dirty_patch_snapshot(
        &self,
        area_width: u16,
        area_height: u16,
    ) -> Option<TerminalDirtyPatchSnapshot> {
        // PTY/resize writers announce changes before locking the terminal core.
        // Exclude them until rows and metadata have been paired with their revision.
        let _content_guard = self
            .content_write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let revision = self.content_seq();
        if !revision.is_multiple_of(2) {
            return None;
        }
        let patch = self.terminal.collect_dirty_patch(area_width, area_height);
        if matches!(patch, TerminalDirtyPatchOutcome::Fallback) {
            return None;
        }
        let snapshot = TerminalDirtyPatchSnapshot {
            patch,
            content_revision: revision,
            scroll_metrics: self.scroll_metrics(),
            mouse_reporting: self.mouse_reporting_enabled(),
            sgr_pixel_mouse: self.sgr_pixel_mouse_enabled(),
            alternate_screen_active: self.alternate_screen_active(),
            graphics_may_have_placements: crate::kitty_graphics::is_enabled()
                && self.kitty_graphics_may_have_placements(),
        };
        (self.content_seq() == revision).then_some(snapshot)
    }

    pub fn visible_hyperlinks(&self, area: Rect) -> Vec<((u16, u16), String, String)> {
        self.terminal.visible_hyperlinks(area)
    }

    pub(crate) fn link_regions_at(
        &self,
        col: u16,
        row: u16,
        resolve: fn(&str, usize) -> Option<std::ops::Range<usize>>,
    ) -> Vec<crate::api::schema::PaneLinkRegion> {
        self.terminal.link_regions_at(col, row, resolve)
    }

    pub(crate) fn link_target_at(&self, col: u16, row: u16) -> Option<crate::ghostty::LinkTarget> {
        self.terminal.link_target_at(col, row)
    }

    pub(crate) fn kitty_graphics_may_have_placements(&self) -> bool {
        self.terminal.kitty_graphics_may_have_placements()
    }

    pub fn kitty_image_placements_with_data_filter<F>(
        &self,
        needs_data: F,
    ) -> Vec<crate::ghostty::KittyImagePlacement>
    where
        F: FnMut(crate::ghostty::KittyImageDescriptor) -> bool,
    {
        self.terminal
            .kitty_image_placements_with_data_filter(needs_data)
    }

    pub(crate) fn kitty_image_fingerprints(&self, image_ids: &[u32]) -> Vec<Option<u64>> {
        self.terminal.kitty_image_fingerprints(image_ids)
    }

    pub fn keyboard_protocol(&self) -> crate::input::KeyboardProtocol {
        let fallback = crate::input::KeyboardProtocol::from_kitty_flags(
            self.kitty_keyboard_flags.load(Ordering::Relaxed),
        );
        self.terminal.keyboard_protocol(fallback)
    }

    pub fn modify_other_keys_level(&self) -> u8 {
        self.terminal.modify_other_keys_level()
    }

    pub fn encode_terminal_key(&self, key: crate::input::TerminalKey) -> Vec<u8> {
        self.terminal.encode_terminal_key(key)
    }

    pub(crate) fn encode_application_scroll(
        &self,
        intent: crate::api::schema::PaneApplicationScrollIntent,
        count: u16,
    ) -> Option<Vec<u8>> {
        self.terminal.encode_application_scroll(intent, count)
    }

    /// When input from a user or caller last reached the PTY, in unix ms.
    pub fn last_input_at_ms(&self) -> Option<i64> {
        self.input.last_at_ms()
    }

    /// The pane's input record, for a path that delivers input elsewhere
    /// (an `agent.message` note).
    pub(crate) fn input_activity(&self) -> Arc<InputActivity> {
        Arc::clone(&self.input)
    }

    /// When a keystroke or paste typed in an attached client last reached
    /// the PTY, in unix ms. An API write never moves it.
    pub fn last_human_input_at_ms(&self) -> Option<i64> {
        self.input.last_human_at_ms()
    }

    /// A write on behalf of a caller (an API method or an agent command).
    pub fn try_send_bytes(&self, bytes: Bytes) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.try_send_bytes_from(bytes, InputSource::Caller)
    }

    pub fn try_send_bytes_from(
        &self,
        bytes: Bytes,
        source: InputSource,
    ) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.take_back_own_size();
        let sent = self.io.try_send_bytes(bytes);
        if sent.is_ok() {
            self.input.stamp_from(source);
        }
        sent
    }

    /// `try_send_bytes` for automatic writes that are not activity: the
    /// history harvest behind a read, and restore or resume launches.
    pub fn try_send_bytes_untracked(
        &self,
        bytes: Bytes,
    ) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.take_back_own_size();
        self.io.try_send_bytes(bytes)
    }

    /// Herdr's input makes core size a terminal another viewer sized back
    /// to herdr's size, and the program repaints for it at once. The grid
    /// takes that size first, so the repaint lands in a grid of its width
    /// instead of wrapping in the other viewer's narrower one, where it
    /// would stay after the grid grows (fork issue 513).
    ///
    /// Not where the stream carries the sizes: core says there where its
    /// repaint for herdr's size begins (fork issue 556).
    fn take_back_own_size(&self) {
        #[cfg(unix)]
        if self.io.sizes_in_stream().is_some() {
            return;
        }
        #[cfg(unix)]
        if let Some((rows, cols)) = self.io.own_size_while_following() {
            let (_, _, cell_width_px, cell_height_px) = self.current_size.get();
            self.resize_grid_to(rows, cols, cell_width_px, cell_height_px, true);
        }
    }

    /// Preflight a complete API command without changing input queue semantics.
    pub(crate) fn validate_input_submission(&self, bytes: &[u8]) -> std::io::Result<()> {
        self.io.validate_input_submission(bytes)
    }

    /// Queues a Submit. It counts as input from now until the writer
    /// answers (core-phase3 D9), so a forwarder waits for that answer.
    pub fn queue_user_input_submission(
        &self,
        text: Bytes,
        enter: Bytes,
        delay: std::time::Duration,
        deadline: Option<std::time::Instant>,
    ) -> std::io::Result<std::sync::mpsc::Receiver<std::io::Result<()>>> {
        self.queue_user_input_submission_gated(text, enter, delay, deadline, None)
    }

    /// A writer of the detector's verdict that a test can hand to another
    /// thread, to play the detection task.
    #[cfg(test)]
    pub(crate) fn test_verdict_publisher(
        &self,
    ) -> impl Fn(terminal::DetectedVerdict) + Send + Sync + 'static {
        let terminal = Arc::clone(&self.terminal);
        move |verdict| terminal.publish_detected_verdict(verdict)
    }

    /// A reader of what the screen detector last published for this pane,
    /// that outlives the borrow of the runtime, for a check that runs on
    /// another thread (fork issue 514). A pane whose program reports its own
    /// status (`DetectionAuthority::Program`) has no detector verdict: the
    /// task publishes nothing there, so what it left behind could be stale
    /// and must not refuse a send.
    pub(crate) fn detected_verdict_reader(
        &self,
    ) -> impl Fn() -> terminal::DetectedVerdict + Send + Sync + 'static {
        let terminal = Arc::clone(&self.terminal);
        let authority = Arc::clone(&self.detection_authority);
        move || detected_verdict_unless_program_authority(&terminal, &authority)
    }

    /// As `queue_user_input_submission`, with a check the writer runs right
    /// before the Enter; an `Err` from it skips the Enter and answers the
    /// submission with that error (fork issue 514).
    pub(crate) fn queue_user_input_submission_gated(
        &self,
        text: Bytes,
        enter: Bytes,
        delay: std::time::Duration,
        deadline: Option<std::time::Instant>,
        gate: Option<SubmitGate>,
    ) -> std::io::Result<std::sync::mpsc::Receiver<std::io::Result<()>>> {
        self.take_back_own_size();
        let delivered = self
            .io
            .queue_user_input_submission_gated(text, enter, delay, deadline, gate)?;
        self.input.submit_queued();
        let input = Arc::clone(&self.input);
        let (forward, answer) = std::sync::mpsc::channel();
        let spawned = crate::thread_spawn::spawn_named_with(
            "herdr-submit-input",
            (delivered, forward),
            move |(delivered, forward)| {
                let result = delivered.recv();
                input.submit_settled();
                if let Ok(result) = result {
                    let _ = forward.send(result);
                }
            },
        );
        match spawned {
            Ok(()) => Ok(answer),
            // No forwarder: the caller waits on the writer itself, and the
            // Submit counts only as the input it stamped.
            Err(((delivered, _), err)) => {
                tracing::warn!(err = %err, "could not watch a queued submit");
                self.input.submit_settled();
                Ok(delivered)
            }
        }
    }

    pub fn try_send_paste_from(
        &self,
        text: String,
        source: InputSource,
    ) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.try_send_bytes_from(self.paste_payload(text), source)
    }

    fn paste_payload(&self, text: String) -> Bytes {
        let text = crate::platform::prepare_paste_text_for_pty(text);
        let bracketed = self.bracketed_paste_enabled();
        let payload = if bracketed {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text
        };
        Bytes::from(payload)
    }

    pub fn try_send_focus_event(&self, event: crate::ghostty::FocusEvent) -> bool {
        if !self.focus_reporting_enabled() {
            return false;
        }
        // A view sends no focus reports: the far herdr's focus is the
        // program's (core-phase5 D6).
        #[cfg(unix)]
        if self.io.view_size().is_some() {
            return false;
        }

        let Ok(bytes) = crate::ghostty::encode_focus(event) else {
            return false;
        };
        if let Err(err) = self.try_send_bytes(Bytes::from(bytes)) {
            warn!(err = %err, ?event, "failed to forward pane focus event");
        }
        true
    }

    pub fn wheel_routing(&self) -> Option<WheelRouting> {
        self.terminal.wheel_routing()
    }

    pub(crate) fn screen_text_snapshot(
        &self,
    ) -> Option<(
        crate::ghostty::ActiveScreen,
        u16,
        Vec<crate::ghostty::ScreenTextRow>,
    )> {
        let result = self.terminal.screen_text_snapshot();
        self.compression.wake();
        result
    }

    pub fn encode_mouse_button(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        if !self.mouse_reporting_enabled() {
            return None;
        }
        self.terminal.encode_mouse_button(kind, position, modifiers)
    }

    pub(crate) fn encode_mouse_motion(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        self.terminal.encode_mouse_motion(kind, position, modifiers)
    }

    pub(crate) fn encode_mouse_wheel(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        if self.wheel_routing()? != WheelRouting::MouseReport {
            return None;
        }
        self.terminal.encode_mouse_wheel(kind, position, modifiers)
    }

    pub(crate) fn pixel_size(&self) -> Option<(u32, u32)> {
        let (rows, cols, cell_width_px, cell_height_px) = self.current_size.get();
        let width = u32::from(cols).checked_mul(cell_width_px)?;
        let height = u32::from(rows).checked_mul(cell_height_px)?;
        (width > 0 && height > 0).then_some((width, height))
    }

    pub fn encode_alternate_scroll(
        &self,
        kind: crossterm::event::MouseEventKind,
    ) -> Option<Vec<u8>> {
        if self.wheel_routing()? != WheelRouting::AlternateScroll {
            return None;
        }
        let key = match kind {
            crossterm::event::MouseEventKind::ScrollUp => crossterm::event::KeyCode::Up,
            crossterm::event::MouseEventKind::ScrollDown => crossterm::event::KeyCode::Down,
            _ => return None,
        };
        Some(self.encode_terminal_key(crate::input::TerminalKey::new(
            key,
            crossterm::event::KeyModifiers::empty(),
        )))
    }

    /// Get the current working directory of the child shell process.
    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        if let Some(cwd) = self
            .reported_cwd
            .lock()
            .ok()
            .and_then(|reported_cwd| reported_cwd.clone())
        {
            return Some(cwd);
        }

        // What the detection task last resolved, which sees the shell a wrapper
        // runs one PTY below. A lock and a clone: the walk that produced it
        // happened on the pane's own cadence, not here.
        if let Some(cwd) = self
            .resolved_cwd
            .lock()
            .ok()
            .and_then(|resolved_cwd| resolved_cwd.clone())
        {
            return Some(cwd);
        }

        let pid = self.child_pid.load(Ordering::Relaxed);
        crate::platform::pane_process_cwd(pid)
    }

    /// The directory `cwd` would answer from what the pane already knows (the
    /// shell's own report, or what detection last resolved). Two locks and a
    /// clone: no process lookup, so it is fit for a poll.
    pub fn cached_cwd(&self) -> Option<std::path::PathBuf> {
        let reported = self.reported_cwd.lock().ok().and_then(|cwd| cwd.clone());
        reported.or_else(|| self.resolved_cwd.lock().ok().and_then(|cwd| cwd.clone()))
    }

    pub fn cwd_for_persistence(&self) -> Option<std::path::PathBuf> {
        let pid = self.child_pid.load(Ordering::Acquire);
        let exited = self.cwd_process_exited.load(Ordering::Acquire);
        if let Some(cwd) = (!exited)
            .then(|| crate::platform::pane_process_cwd(pid))
            .flatten()
            .filter(|cwd| cwd.is_absolute())
        {
            // Persistence observations must not change OSC authority or follow-cwd behavior.
            if let Ok(mut known) = self.persistence_cwd.lock() {
                *known = Some(cwd.clone());
            }
            return Some(cwd);
        }
        self.persistence_cwd
            .lock()
            .ok()
            .and_then(|cwd| cwd.clone())
            .or_else(|| self.reported_cwd.lock().ok().and_then(|cwd| cwd.clone()))
    }

    /// The pane's program as it was right after it started, and the agent
    /// detection holds in it, for the dead-program check before a resume
    /// (core-phase3 D2). A core pane's program is the one core named.
    pub fn program_identities(
        &self,
    ) -> (
        Option<crate::platform::ProgramIdentity>,
        Option<crate::platform::ProgramIdentity>,
    ) {
        let program = self
            .io
            .core_terminal()
            .map_or(self.program, |link| link.program);
        let agent = self.agent_program.lock().ok().and_then(|agent| *agent);
        (program, agent)
    }

    /// Whether this runtime's program has reported its exit.
    pub fn exit_reported(&self) -> bool {
        self.cwd_process_exited.load(Ordering::Acquire)
    }

    pub fn child_pid(&self) -> Option<u32> {
        let pid = self.child_pid.load(Ordering::Acquire);
        (pid > 0).then_some(pid)
    }

    /// The foreground process group whose facts this pane reports.
    ///
    /// Its own, unless the detection probe identified an agent one PTY below —
    /// behind a recognised wrapper — in which case the group that agent was
    /// identified in. Reading the wrapper's group instead would have the pane
    /// advertise a directory its session has never been in.
    #[cfg(unix)]
    fn reported_foreground_process_group_id(&self) -> Option<u32> {
        let nested = self.nested_agent_process_group_id.load(Ordering::Relaxed);
        if nested > 0 {
            return Some(nested);
        }
        self.io.foreground_process_group_id()
    }

    /// The directory a pane created from this one should start in: the running
    /// foreground command's, or the pane's own when nothing is running.
    pub fn follow_cwd(&self) -> Option<std::path::PathBuf> {
        #[cfg(unix)]
        {
            let child_pid = self.child_pid.load(Ordering::Acquire);
            let leader = self.reported_foreground_process_group_id();
            // A leader that *is* the pane's own child is not a command to
            // follow - it is the shell at its prompt, or a wrapper whose
            // directory is frozen at launch. Either way `cwd` has the better
            // answer, because it sees the shell a wrapper runs one PTY below.
            if leader.is_none_or(|leader| leader == child_pid) {
                return self.cwd();
            }
            leader.and_then(usable_process_cwd).or_else(|| self.cwd())
        }

        #[cfg(not(unix))]
        {
            self.cwd()
        }
    }

    /// Get the current working directory of the process group controlling the pane PTY.
    pub fn foreground_cwd(&self) -> Option<std::path::PathBuf> {
        #[cfg(unix)]
        {
            let pid = self.child_pid.load(Ordering::Acquire);
            let shell_cwd = absolute_process_cwd(pid);
            let foreground_pgid = self
                .reported_foreground_process_group_id()
                .or_else(|| crate::platform::foreground_process_group_id(pid));
            let leader_cwd = foreground_pgid.and_then(absolute_process_cwd);

            // The group leader's cwd is authoritative (issue #3270): a helper
            // process that chdirs elsewhere inside the same foreground group
            // must not override it. Scan other members only when the leader's
            // cwd cannot be read at all.
            leader_cwd
                .or_else(|| foreground_member_cwd_different_from_shell(pid, shell_cwd.as_ref()))
        }

        #[cfg(not(unix))]
        {
            None
        }
    }
}

#[cfg(test)]
impl PaneRuntime {
    /// The agent process detection would publish (core-phase3 D2, D9).
    #[cfg(unix)]
    pub(crate) fn test_set_agent_program(&self, agent: Option<crate::platform::ProgramIdentity>) {
        *self.agent_program.lock().unwrap() = agent;
    }

    #[cfg(unix)]
    pub(crate) fn test_enable_kitty_source_forwarding(&self) {
        let mut core = self.terminal.ghostty.core.lock().unwrap();
        core.terminal.enable_kitty_graphics().unwrap();
        core.terminal.set_kitty_source_forwarding(true).unwrap();
    }

    pub(crate) fn test_with_channel(cols: u16, rows: u16) -> (Self, mpsc::Receiver<Bytes>) {
        Self::test_with_channel_and_scrollback_bytes(cols, rows, 0, &[], 4)
    }

    pub(crate) fn test_with_channel_capacity(
        cols: u16,
        rows: u16,
        capacity: usize,
    ) -> (Self, mpsc::Receiver<Bytes>) {
        Self::test_with_channel_and_scrollback_bytes(cols, rows, 0, &[], capacity)
    }

    pub(crate) fn test_with_screen_bytes(cols: u16, rows: u16, bytes: &[u8]) -> Self {
        Self::test_with_scrollback_bytes(cols, rows, 0, bytes)
    }

    #[cfg(unix)]
    pub(crate) fn test_start_basic_detection(&mut self) -> mpsc::Receiver<AppEvent> {
        if let Some(handle) = self.detect_handle.take() {
            handle.abort();
        }
        let (events, receiver) = mpsc::channel(8);
        let (handle, reset, release) = spawn_basic_detection_task(
            self.pane_id,
            self.child_pid.clone(),
            self.nested_agent_process_group_id.clone(),
            self.resolved_cwd.clone(),
            self.terminal.clone(),
            self.content_seq.clone(),
            self.detection_content_seq.clone(),
            self.detection_authority.clone(),
            self.self_reported_agent_active.clone(),
            self.managed_start_probe_window.clone(),
            self.agent_program.clone(),
            events,
            None,
        );
        self.detect_handle = Some(handle);
        self.detect_reset_notify = reset;
        self.pending_release = release;
        receiver
    }

    #[cfg(unix)]
    pub(crate) async fn test_wait_for_detection_reads(&self, expected: usize) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while self
                .terminal
                .ghostty
                .detection_text_reads
                .load(Ordering::Relaxed)
                < expected
            {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("detection task should extract fresh text");
    }

    pub(crate) fn test_detection_text_reads(&self) -> usize {
        self.terminal
            .ghostty
            .detection_text_reads
            .load(Ordering::Relaxed)
    }

    pub(crate) fn test_scroll_metrics_reads(&self) -> usize {
        self.terminal
            .ghostty
            .scroll_metrics_reads
            .load(Ordering::Relaxed)
    }

    pub(crate) fn test_contend_during_dirty_collection(
        &self,
        bytes: Vec<u8>,
    ) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<bool>) {
        let terminal = self.terminal.clone();
        let sequence = self.content_seq.clone();
        let write_lock = self.content_write_lock.clone();
        let pane_id = self.pane_id;
        let (start_tx, start_rx) = std::sync::mpsc::channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        self.terminal
            .ghostty
            .core
            .lock()
            .unwrap()
            .dirty_collection_hook = Some(Box::new(move || {
            start_tx.send(()).unwrap();
            ready_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
        }));
        let writer = std::thread::spawn(move || {
            start_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let guard = match write_lock.try_lock() {
                Ok(guard) => Some(guard),
                Err(std::sync::TryLockError::WouldBlock) => None,
                Err(error) => panic!("poisoned content lock: {error}"),
            };
            let announced = guard.is_some();
            if announced {
                sequence.fetch_add(1, Ordering::AcqRel);
                assert!(matches!(
                    terminal.ghostty.core.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                ));
            }
            ready_tx.send(()).unwrap();
            let _ = release_rx.recv();
            let _guard = guard.unwrap_or_else(|| {
                let guard = write_lock.lock().unwrap();
                sequence.fetch_add(1, Ordering::AcqRel);
                guard
            });
            let (tx, _rx) = mpsc::channel(1);
            let _ = terminal.process_pty_bytes(pane_id, 0, &bytes, &tx);
            sequence.fetch_add(1, Ordering::Release);
            announced
        });
        (release_tx, writer)
    }

    pub(crate) fn test_process_pty_bytes(&self, bytes: &[u8]) -> Vec<Bytes> {
        let _content_write_guard = match self.content_write_lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        self.content_seq.fetch_add(1, Ordering::AcqRel);
        let (tx, _rx) = mpsc::channel(1);
        let result = self.terminal.process_pty_bytes(self.pane_id, 0, bytes, &tx);
        self.content_seq.fetch_add(1, Ordering::Release);
        self.compression.wake();
        result.terminal_responses
    }

    pub(crate) fn test_with_scrollback_bytes(
        cols: u16,
        rows: u16,
        scrollback_limit_bytes: usize,
        bytes: &[u8],
    ) -> Self {
        Self::test_with_channel_and_scrollback_bytes(cols, rows, scrollback_limit_bytes, bytes, 4).0
    }

    pub(crate) fn test_with_channel_and_scrollback_bytes(
        cols: u16,
        rows: u16,
        scrollback_limit_bytes: usize,
        bytes: &[u8],
        channel_capacity: usize,
    ) -> (Self, mpsc::Receiver<Bytes>) {
        let (tx, rx) = mpsc::channel(channel_capacity);
        let (resize_tx, _resize_rx) = watch::channel((rows, cols, 0, 0));
        let mut terminal =
            crate::ghostty::Terminal::new(cols, rows, scrollback_limit_bytes).unwrap();
        // Runtime fixtures model the default config, which enables graphics.
        terminal.enable_kitty_graphics().unwrap();
        terminal.write(bytes);
        let pane_id = PaneId::from_raw(0);
        let terminal = Arc::new(PaneTerminal::new(
            GhosttyPaneTerminal::new(terminal, tx.clone()).unwrap(),
        ));
        let compression = TerminalCompressionTask::spawn(pane_id, terminal.clone());

        (
            Self {
                pane_id,
                terminal,
                io: PaneIo::TestChannel {
                    sender: tx,
                    resize_tx,
                },
                current_size: GridSize::new((rows, cols, 0, 0)),
                child_pid: Arc::new(AtomicU32::new(0)),
                program: None,
                agent_program: Arc::new(Mutex::new(None)),
                #[cfg(unix)]
                nested_agent_process_group_id: Arc::new(AtomicU32::new(0)),
                reported_cwd: Arc::new(Mutex::new(None)),
                persistence_cwd: Arc::new(Mutex::new(None)),
                cwd_process_exited: Arc::new(AtomicBool::new(false)),
                resolved_cwd: Arc::new(Mutex::new(None)),
                child_wait_completed: None,
                kitty_keyboard_flags: Arc::new(AtomicU16::new(0)),
                content_seq: Arc::new(AtomicU64::new(0)),
                content_write_lock: Arc::new(Mutex::new(())),
                detection_content_seq: Arc::new(AtomicU64::new(0)),
                detection_authority: Arc::new(AtomicU8::new(DetectionAuthority::Process as u8)),
                self_reported_agent_active: Arc::new(AtomicBool::new(false)),
                managed_start_probe_window: Arc::new(Mutex::new(None)),
                detect_reset_notify: Arc::new(Notify::new()),
                pending_release: Arc::new(Mutex::new(None)),
                preserve_processes_on_drop: true,
                compression,
                input: Arc::default(),
                detect_handle: Some(tokio::spawn(async {}).abort_handle()),
            },
            rx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::ffi::OsStr;

    // core-status-mirror D5: the record herdr mirrors comes back in the pane's
    // own output. It must not change what herdr shows or detects.
    #[tokio::test]
    async fn a_mirrored_status_record_in_the_output_changes_nothing_herdr_reads() {
        let runtime = PaneRuntime::test_with_screen_bytes(
            40,
            4,
            b"\xe2\x9c\xbb Thinking\x1b[0m\r\n> waiting for input",
        );
        let (visible, detection) = (runtime.visible_text(), runtime.detection_text());
        for word in [
            CoreStatusWord::Working,
            CoreStatusWord::Blocked,
            CoreStatusWord::Done,
            CoreStatusWord::Idle,
        ] {
            let record = CoreStatusRecord::Report {
                word,
                app: CoreStatusApp::parse("claude"),
            };
            let replies = runtime.test_process_pty_bytes(&record.encode());
            assert!(replies.is_empty(), "{word:?}: no reply to the program");
        }
        let replies = runtime.test_process_pty_bytes(&CoreStatusRecord::Clear.encode());
        assert!(replies.is_empty());
        assert_eq!(runtime.visible_text(), visible);
        assert_eq!(runtime.detection_text(), detection);
    }

    #[tokio::test]
    async fn clear_scrollback_invalidates_the_unidentified_text_cache() {
        let runtime = PaneRuntime::test_with_scrollback_bytes(
            12,
            3,
            100_000,
            b"old1\r\nold2\r\nold3\r\nold4\r\nprompt",
        );
        let mut cache = DetectionTextCache::default();
        let reads = Cell::new(0);
        let refresh = |cache: &mut DetectionTextCache| {
            cache.refresh(None, &runtime.content_seq, || {
                reads.set(reads.get() + 1);
                runtime.terminal.detection_text_for_cache()
            })
        };
        refresh(&mut cache);
        assert!(!refresh(&mut cache));
        assert_eq!(reads.get(), 1);
        runtime.clear_scrollback();
        refresh(&mut cache);
        assert_eq!(
            reads.get(),
            2,
            "a scrollback purge must not reuse text cached before it"
        );
        assert_eq!(cache.text, runtime.detection_text());
    }

    #[tokio::test]
    async fn unidentified_text_cache_tracks_runtime_mutations_not_viewport_scroll() {
        let runtime = PaneRuntime::test_with_scrollback_bytes(
            12,
            3,
            100_000,
            b"old\r\nold\r\nabcdefghijklmnop\r\nprompt",
        );
        let mut cache = DetectionTextCache::default();
        let reads = Cell::new(0);
        let refresh = |cache: &mut DetectionTextCache| {
            cache.refresh(None, &runtime.content_seq, || {
                reads.set(reads.get() + 1);
                runtime.terminal.detection_text_for_cache()
            })
        };
        assert!(
            refresh(&mut cache),
            "seeded history must be read at revision zero"
        );
        assert_eq!(reads.get(), 1);
        runtime.scroll_up(2);
        assert!(!refresh(&mut cache));
        assert_eq!(
            reads.get(),
            1,
            "viewport scrolling must not rebuild bottom text"
        );
        assert_eq!(cache.text, runtime.detection_text());

        // Control-only and fragmented output still invalidate the physical read,
        // but do not manufacture a text change for acquisition scheduling.
        runtime.test_process_pty_bytes(b"\x1b]0;title\x07\x1b[");
        assert!(!refresh(&mut cache));
        assert_eq!(reads.get(), 2);
        runtime.test_process_pty_bytes(b"2J\x1b[Hupdated");
        assert!(refresh(&mut cache));
        assert_eq!(reads.get(), 3);
        assert_eq!(cache.text, runtime.detection_text());

        runtime.resize(4, 8, 0, 0);
        refresh(&mut cache);
        assert_eq!(reads.get(), 4);
        assert_eq!(cache.text, runtime.detection_text());
        runtime.clear_screen().unwrap();
        refresh(&mut cache);
        assert_eq!(reads.get(), 5);
        assert_eq!(cache.text, runtime.detection_text());
        runtime.test_process_pty_bytes(b"\x1b[?1049halt");
        assert!(refresh(&mut cache));
        assert_eq!(reads.get(), 6);
        assert_eq!(cache.text, runtime.detection_text());
        assert!(!refresh(&mut cache));
        assert_eq!(reads.get(), 6);
        runtime.test_process_pty_bytes(b"\x1b[?1049l");
        assert!(refresh(&mut cache));
        assert_eq!(reads.get(), 7);
        assert_eq!(cache.text, runtime.detection_text());
        assert!(!cache.text.contains("alt"));
        assert!(!refresh(&mut cache));
        assert_eq!(reads.get(), 7);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unidentified_text_cache_resets_with_adopted_runtime_and_recreation() {
        let mut runtime = PaneRuntime::test_with_screen_bytes(20, 4, b"first runtime");
        let _events = runtime.test_start_basic_detection();
        runtime.test_wait_for_detection_reads(1).await;
        let revision = runtime.content_seq();
        runtime.reset_agent_detection();
        runtime.test_wait_for_detection_reads(2).await;
        assert_eq!(
            runtime.content_seq(),
            revision,
            "reset does not require output"
        );
        drop(runtime);

        // A new runtime can reuse both the pane identity and revision zero. Its
        // detector must not inherit the previous runtime's text or revision.
        let mut recreated = PaneRuntime::test_with_screen_bytes(20, 4, b"second runtime");
        assert_eq!(recreated.content_seq(), revision);
        let _events = recreated.test_start_basic_detection();
        recreated.test_wait_for_detection_reads(1).await;
        assert!(recreated.visible_text().contains("second runtime"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unidentified_text_cache_resets_in_spawned_runtime_without_output() {
        let (events, _event_rx) = mpsc::channel(8);
        let runtime = PaneRuntime::spawn_shell_command(
            PaneId::from_raw(42),
            4,
            20,
            std::env::temp_dir(),
            "printf 'cache-ready'; exec sleep 30",
            &PaneLaunchEnv::default(),
            AgentDetection::Enabled,
            RuntimeChoice::Preferred,
            0,
            crate::terminal_theme::TerminalTheme::default(),
            None,
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        )
        .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !runtime.visible_text().contains("cache-ready") {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("shell should populate the terminal");
        // The first reset guarantees a populated read even if the initial tick
        // preceded shell output. The second proves that a warm cache is cleared.
        let revision = {
            let _write = runtime.content_write_lock.lock().unwrap();
            runtime.content_seq()
        };
        for _ in 0..2 {
            let reads = runtime
                .terminal
                .ghostty
                .detection_text_reads
                .load(Ordering::Relaxed);
            runtime.reset_agent_detection();
            runtime.test_wait_for_detection_reads(reads + 1).await;
        }
        assert_eq!(runtime.content_seq(), revision);
        runtime.shutdown();
    }

    #[tokio::test]
    async fn clear_pane_preserves_wrapped_input_and_unfinished_vt_sequence() {
        let (runtime, mut rx) = PaneRuntime::test_with_channel_and_scrollback_bytes(
            10,
            5,
            100_000,
            b"old\r\nold\r\nold\r\nold\r\nold\r\n\x1b[32m$ abcdefghijklmnop\x1b[1A\x1b[4G\x1b[",
            4,
        );
        let before = runtime.content_seq();
        runtime.scroll_up(1);
        runtime.clear_screen().unwrap();
        let snapshot = runtime.collect_dirty_patch_snapshot(10, 5).unwrap();
        assert!(snapshot.content_revision > before);
        assert!(!matches!(snapshot.patch, TerminalDirtyPatchOutcome::Clean));
        let metrics = runtime.scroll_metrics().unwrap();
        assert_eq!(metrics.max_offset_from_bottom, 0);
        assert_eq!(metrics.offset_from_bottom, 0);
        let text = runtime.recent_unwrapped_text_snapshot(100).text;
        assert!(text.contains("$ abcdefghijklmnop"), "{text:?}");
        assert!(!text.contains("old"), "{text:?}");
        runtime.test_process_pty_bytes(b"5 q");
        assert!(!runtime.visible_text().contains("5 q"));
        assert!(rx.try_recv().is_err(), "clear must not send child input");
    }

    #[tokio::test]
    async fn clear_pane_preserves_alternate_screen_and_primary_history() {
        let runtime = PaneRuntime::test_with_scrollback_bytes(
            20,
            4,
            100_000,
            b"one\r\ntwo\r\nthree\r\nfour\r\nfive\x1b[?1049halt app",
        );
        let before = runtime.visible_text();
        runtime.clear_screen().unwrap();
        assert_eq!(runtime.visible_text(), before);
        runtime.test_process_pty_bytes(b"\x1b[?1049l");
        assert!(runtime
            .recent_unwrapped_text_snapshot(100)
            .text
            .contains("one"));
        runtime.clear_screen().unwrap();
        assert!(!runtime
            .recent_unwrapped_text_snapshot(100)
            .text
            .contains("one"));
        assert!(runtime.visible_text().contains("five"));
    }

    #[tokio::test]
    async fn dirty_patch_snapshot_keeps_clean_metadata_and_terminal_fallback() {
        let (runtime, _rx) = PaneRuntime::test_with_channel(20, 4);
        runtime
            .collect_dirty_patch_snapshot(20, 4)
            .expect("initial snapshot");
        runtime.test_process_pty_bytes(b"\x1b[?1003h\x1b[?1016h");
        let snapshot = runtime
            .collect_dirty_patch_snapshot(20, 4)
            .expect("mode snapshot");
        assert!(matches!(snapshot.patch, TerminalDirtyPatchOutcome::Clean));
        assert_eq!(snapshot.content_revision, runtime.content_seq());
        assert!(snapshot.content_revision.is_multiple_of(2));
        assert!(snapshot.mouse_reporting);
        assert!(snapshot.sgr_pixel_mouse);
        assert!(!snapshot.alternate_screen_active);

        runtime.test_process_pty_bytes(b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\");
        assert!(runtime.collect_dirty_patch_snapshot(20, 4).is_none());
        assert!(runtime.content_write_lock.try_lock().is_ok());
    }

    #[tokio::test]
    async fn dirty_patch_snapshot_tracks_serialized_scroll_and_resize() {
        let runtime = PaneRuntime::test_with_scrollback_bytes(
            20,
            4,
            100_000,
            b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix",
        );
        runtime
            .collect_dirty_patch_snapshot(20, 4)
            .expect("live snapshot");
        runtime.scroll_up(1);
        let scrolled = runtime
            .collect_dirty_patch_snapshot(20, 4)
            .expect("scrolled snapshot");
        assert_eq!(
            scrolled.scroll_metrics.expect("metrics").offset_from_bottom,
            1
        );
        runtime.scroll_reset();
        runtime.resize(5, 24, 0, 0);
        let resized = runtime
            .collect_dirty_patch_snapshot(24, 5)
            .expect("resized snapshot");
        let metrics = resized.scroll_metrics.expect("resized metrics");
        assert_eq!(metrics.offset_from_bottom, 0);
        assert_eq!(metrics.viewport_rows, 5);
        assert!(resized.content_revision.is_multiple_of(2));
        let TerminalDirtyPatchOutcome::Patch(patch) = resized.patch else {
            panic!("resize must dirty the viewport");
        };
        assert_eq!(patch.rows.len(), 5);
        assert!(patch.rows.iter().all(|(_, cells)| cells.len() == 24));
    }

    #[test]
    fn pane_launch_env_removes_outer_agent_identity() {
        let keys = [
            "CODEX_THREAD_ID",
            "OMPCODE",
            "CLAUDECODE",
            "CLAUDE_CODE_CHILD_SESSION",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_MESSAGING_TOKEN",
        ];
        let mut cmd = CommandBuilder::new("shell");
        for key in keys {
            cmd.env(key, "outer-session");
        }
        cmd.env("ANTHROPIC_API_KEY", "fake-api-key");
        cmd.env("DISPLAY", ":42");

        apply_pane_launch_env(&mut cmd, &PaneLaunchEnv::default());

        for key in keys {
            assert!(cmd.get_env(key).is_none(), "{key} must not leak into panes");
        }
        assert_eq!(
            cmd.get_env("ANTHROPIC_API_KEY"),
            Some(OsStr::new("fake-api-key"))
        );
        assert_eq!(cmd.get_env("DISPLAY"), Some(OsStr::new(":42")));
    }

    #[test]
    fn pane_terminal_identity_removes_outer_terminal_identity() {
        let keys = [
            "ITERM_SESSION_ID",
            "LC_TERMINAL",
            "LC_TERMINAL_VERSION",
            "WEZTERM_PANE",
            "KITTY_WINDOW_ID",
            "WT_SESSION",
            "TMUX",
            "TMUX_PANE",
            "STY",
            "ZELLIJ",
            "ZELLIJ_SESSION_NAME",
            "ZELLIJ_PANE_ID",
        ];
        let mut cmd = CommandBuilder::new("shell");
        for key in keys {
            cmd.env(key, "outer-session");
        }
        cmd.env("TERM_PROGRAM", "iTerm.app");
        cmd.env("TERM_PROGRAM_VERSION", "outer-version");

        apply_pane_terminal_env(&mut cmd);

        for key in keys {
            assert!(cmd.get_env(key).is_none(), "{key} must not leak into panes");
        }
        assert_eq!(cmd.get_env("TERM_PROGRAM"), Some(OsStr::new("herdr")));
        assert_eq!(
            cmd.get_env("TERM_PROGRAM_VERSION"),
            Some(OsStr::new(&crate::build_info::version()))
        );
    }

    #[test]
    fn pane_terminal_env_tells_fish_that_herdr_reflows() {
        let mut cmd = CommandBuilder::new("shell");
        cmd.env_remove(FISH_HANDLE_REFLOW_ENV_VAR);
        apply_pane_terminal_env(&mut cmd);
        assert_eq!(
            cmd.get_env(FISH_HANDLE_REFLOW_ENV_VAR),
            Some(OsStr::new("0"))
        );
    }

    #[test]
    fn pane_terminal_env_keeps_existing_fish_handle_reflow_entry() {
        let mut cmd = CommandBuilder::new("shell");
        cmd.env(FISH_HANDLE_REFLOW_ENV_VAR, "1");
        apply_pane_terminal_env(&mut cmd);
        apply_pane_launch_env(&mut cmd, &PaneLaunchEnv::default());
        assert_eq!(
            cmd.get_env(FISH_HANDLE_REFLOW_ENV_VAR),
            Some(OsStr::new("1"))
        );
    }

    #[test]
    fn pane_terminal_env_sets_lowercase_fish_handle_reflow_beside_other_casing() {
        let mut cmd = CommandBuilder::new("shell");
        cmd.env_remove(FISH_HANDLE_REFLOW_ENV_VAR);
        cmd.env("FISH_HANDLE_REFLOW", "1");
        apply_pane_terminal_env(&mut cmd);
        assert!(cmd
            .iter_full_env_as_str()
            .any(|entry| entry == (FISH_HANDLE_REFLOW_ENV_VAR, "0")));
    }

    #[test]
    fn pane_launch_env_explicit_fish_handle_reflow_wins() {
        let mut explicit = CommandBuilder::new("shell");
        explicit.env_remove(FISH_HANDLE_REFLOW_ENV_VAR);
        apply_pane_terminal_env(&mut explicit);
        apply_pane_launch_env(
            &mut explicit,
            &PaneLaunchEnv::from_extra(vec![(FISH_HANDLE_REFLOW_ENV_VAR.into(), "1".into())]),
        );
        assert_eq!(
            explicit.get_env(FISH_HANDLE_REFLOW_ENV_VAR),
            Some(OsStr::new("1"))
        );
    }

    #[test]
    fn pane_launch_env_allows_explicit_session_identity() {
        let extra = vec![
            ("CLAUDE_CODE_CHILD_SESSION".into(), "1".into()),
            ("CLAUDE_CODE_SESSION_ID".into(), "intentional-child".into()),
            ("CLAUDE_CODE_MESSAGING_TOKEN".into(), "fake-token".into()),
            ("ITERM_SESSION_ID".into(), "intentional-host".into()),
        ];
        let mut cmd = CommandBuilder::new("shell");
        apply_pane_terminal_env(&mut cmd);
        apply_pane_launch_env(&mut cmd, &PaneLaunchEnv::from_extra(extra.clone()));

        for (key, value) in extra {
            assert_eq!(cmd.get_env(key), Some(OsStr::new(&value)));
        }
    }

    #[tokio::test]
    async fn cwd_returns_accepted_report_without_rechecking_filesystem() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock should be after unix epoch")
            .as_nanos();
        let cwd = std::env::temp_dir().join(format!(
            "herdr-reported-cwd-cache-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&cwd).expect("create reported cwd");

        let (runtime, _rx) = PaneRuntime::test_with_channel(80, 24);
        let (events, _event_rx) = mpsc::channel(1);
        publish_reported_cwd(runtime.pane_id, cwd.clone(), &runtime.reported_cwd, &events);
        assert_eq!(
            runtime.reported_cwd.lock().unwrap().as_ref(),
            Some(&cwd),
            "test setup must pass cache admission"
        );

        std::fs::remove_dir(&cwd).expect("remove reported cwd after admission");

        assert_eq!(runtime.cwd(), Some(cwd));
    }

    // Security review M1 (core-phase5 D5): a program on a core machine
    // reports a folder of its own host, here one this Mac also has, and
    // writes to the clipboard. The folder is kept for the save only: it is
    // not this Mac's cwd, so no git lookup, workspace identity or next
    // split starts from it, and no clipboard write reaches a client. The
    // same output from a program on this Mac does both.
    #[tokio::test]
    async fn far_output_sets_no_clipboard_and_its_folder_stays_save_metadata() {
        let here = std::env::temp_dir();
        let requests = || OutputRequests {
            reported_cwd: Some(here.clone()),
            clipboard_writes: vec![b"from far".to_vec()],
        };
        let (runtime, _rx) = PaneRuntime::test_with_channel(80, 24);
        let (events, mut event_rx) = mpsc::channel(8);
        publish_output_requests(
            runtime.pane_id,
            true,
            requests(),
            &runtime.reported_cwd,
            &runtime.persistence_cwd,
            &events,
        );
        assert!(
            event_rx.try_recv().is_err(),
            "no clipboard write, no cwd report"
        );
        assert_eq!(runtime.cwd(), None);
        assert_eq!(runtime.cached_cwd(), None);
        assert_eq!(runtime.follow_cwd(), None);
        assert_eq!(runtime.cwd_for_persistence(), Some(here.clone()));

        let (local, _rx) = PaneRuntime::test_with_channel(80, 24);
        publish_output_requests(
            local.pane_id,
            false,
            requests(),
            &local.reported_cwd,
            &local.persistence_cwd,
            &events,
        );
        assert!(matches!(
            event_rx.try_recv(),
            Ok(AppEvent::TerminalCwdReported { .. })
        ));
        assert!(matches!(
            event_rx.try_recv(),
            Ok(AppEvent::ClipboardWrite { .. })
        ));
        assert_eq!(local.cwd(), Some(here));
    }

    // H1 (core-phase5 D6): a view's pane shows another Mac's terminal, its
    // replayed history included, so its output is far data: inline Kitty
    // graphics only, no clipboard write (OSC 52) and no folder of this Mac
    // (OSC 7), as for a pane on a machine.
    #[cfg(unix)]
    #[test]
    fn a_view_panes_output_is_far_data() {
        let launch = PaneLaunch::ViewCore {
            address: "view-far/t1".into(),
        };
        assert!(launch.far_output());
        assert_eq!(launch.far_cwd(), None);
        assert_eq!(
            kitty_media(launch.far_output()),
            crate::ghostty::KittyMedia::InlineOnly
        );
    }

    #[cfg(unix)]
    #[test]
    fn process_cwd_does_not_require_traversing_the_directory_path() {
        use std::os::unix::fs::PermissionsExt;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock should be after unix epoch")
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "herdr-process-cwd-no-stat-{}-{stamp}",
            std::process::id()
        ));
        let private = base.join("private");
        let cwd = private.join("cwd");
        std::fs::create_dir_all(&cwd).expect("create process cwd");

        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .current_dir(&cwd)
            .spawn()
            .expect("spawn process in cwd");
        let expected_cwd = crate::platform::process_cwd(child.id())
            .expect("resolve process cwd before restricting traversal");
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o000))
            .expect("make cwd path untraversable");

        let path_is_traversable = cwd.is_dir();
        let observed = (!path_is_traversable)
            .then(|| absolute_process_cwd(child.id()))
            .flatten();

        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o755))
            .expect("restore cwd path permissions");
        let _ = child.kill();
        let _ = child.wait();
        std::fs::remove_dir_all(&base).expect("remove process cwd");

        if path_is_traversable {
            eprintln!("skipping untraversable cwd assertion for privileged test process");
            return;
        }
        assert_eq!(observed, Some(expected_cwd));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn follow_cwd_falls_back_to_reported_pane_cwd_without_foreground_group() {
        let (runtime, _rx) = PaneRuntime::test_with_channel(80, 24);
        let cwd = std::env::temp_dir();
        *runtime.reported_cwd.lock().unwrap() = Some(cwd.clone());

        assert_eq!(runtime.follow_cwd(), Some(cwd));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wrapped_pane_reports_the_working_directory_of_the_identified_job() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock should be after unix epoch")
            .as_nanos();
        let nested_cwd = std::env::temp_dir().join(format!(
            "herdr-nested-agent-cwd-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&nested_cwd).expect("create nested agent cwd");
        let expected_cwd = nested_cwd
            .canonicalize()
            .expect("canonical nested agent cwd");
        let mut agent = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .current_dir(&nested_cwd)
            .spawn()
            .expect("spawn stand-in agent in the nested cwd");

        // The wrapper's own directory, which the pane reported before the
        // descent existed.
        let (runtime, _rx) = PaneRuntime::test_with_channel(80, 24);
        let wrapper_cwd = std::env::temp_dir();
        *runtime.reported_cwd.lock().unwrap() = Some(wrapper_cwd.clone());

        let unwrapped = runtime.follow_cwd();
        runtime
            .nested_agent_process_group_id
            .store(agent.id(), Ordering::Relaxed);
        let wrapped = runtime.follow_cwd();

        let _ = agent.kill();
        let _ = agent.wait();
        let _ = std::fs::remove_dir(&nested_cwd);

        assert_eq!(
            unwrapped,
            Some(wrapper_cwd),
            "a pane with no nested identification reports its own facts"
        );
        assert_eq!(wrapped, Some(expected_cwd));
    }

    #[cfg(unix)]
    fn capture_shell_output(command: &str, extra_env: &[(&str, &str)]) -> String {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let output_path = std::env::temp_dir().join(format!(
            "herdr-pane-term-test-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.arg("-c");
        cmd.arg(format!("{command} > '{}'", output_path.display()));
        cmd.cwd(std::env::current_dir().unwrap());
        cmd.env("TERM", "xterm-ghostty");
        cmd.env("COLORTERM", "falsecolor");
        apply_pane_terminal_env(&mut cmd);
        for (key, value) in extra_env {
            cmd.env(key, value);
        }

        let mut child = pair.slave.spawn_command(cmd).unwrap();
        let status = child.wait().unwrap();
        assert!(status.success(), "shell command failed: {status:?}");

        let output = std::fs::read_to_string(&output_path).unwrap();
        let _ = std::fs::remove_file(output_path);
        output
    }

    #[test]
    fn pane_shell_prefers_configured_shell() {
        assert_eq!(
            pane_shell_from("/usr/bin/nu", Some("/bin/bash".to_string())),
            "/usr/bin/nu"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn pane_shell_falls_back_to_shell_env() {
        assert_eq!(
            pane_shell_from("", Some("/bin/bash".to_string())),
            "/bin/bash"
        );
    }

    #[cfg(windows)]
    #[test]
    fn pane_shell_ignores_shell_env_on_windows() {
        assert_eq!(
            pane_shell_from("", Some("c:\\windows\\system32\\cmd.exe".to_string())),
            default_pane_shell()
        );
    }

    #[test]
    fn pane_shell_ignores_empty_values() {
        assert_eq!(
            pane_shell_from("   ", Some("  ".to_string())),
            default_pane_shell()
        );
        assert_eq!(pane_shell_from("", None), default_pane_shell());
    }

    const TEST_EXECUTABLE_IMAGE: u16 = 0x0002;
    const TEST_DLL: u16 = 0x2000;
    const TEST_MACHINE_AMD64: u16 = 0x8664;

    /// Structurally valid PE32+ image, with fields chosen so tests can make it
    /// malformed one way at a time.
    fn windows_test_pe(machine: u16, characteristics: u16, number_of_sections: u16) -> Vec<u8> {
        const PE_OFFSET: u32 = 0x80;
        const COFF_HEADER_LEN: usize = 20;
        const OPTIONAL_HEADER_LEN: u16 = 0x70;
        const SECTION_HEADER_LEN: usize = 40;

        let pe = PE_OFFSET as usize;
        let mut bytes = vec![
            0u8;
            pe + 4
                + COFF_HEADER_LEN
                + OPTIONAL_HEADER_LEN as usize
                + number_of_sections as usize * SECTION_HEADER_LEN
        ];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&PE_OFFSET.to_le_bytes());
        bytes[pe..pe + 4].copy_from_slice(b"PE\0\0");
        bytes[pe + 4..pe + 6].copy_from_slice(&machine.to_le_bytes());
        bytes[pe + 4 + 2..pe + 4 + 4].copy_from_slice(&number_of_sections.to_le_bytes());
        bytes[pe + 4 + 16..pe + 4 + 18].copy_from_slice(&OPTIONAL_HEADER_LEN.to_le_bytes());
        bytes[pe + 4 + 18..pe + 4 + 20].copy_from_slice(&characteristics.to_le_bytes());
        bytes[pe + 24..pe + 26].copy_from_slice(&0x020bu16.to_le_bytes());
        bytes
    }

    #[test]
    fn windows_default_pane_shell_prefers_pwsh_on_path() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-windows-default-shell-pwsh-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pwsh = dir.join("pwsh.exe");
        let image = windows_test_pe(TEST_MACHINE_AMD64, TEST_EXECUTABLE_IMAGE, 1);
        std::fs::write(&pwsh, image).unwrap();
        let path = std::env::join_paths([&dir]).unwrap();

        let resolved = default_windows_pane_shell(Some(path));
        let expected = pwsh.into_os_string().into_string().unwrap();

        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(resolved, expected);
    }

    #[test]
    fn windows_default_pane_shell_falls_back_to_inbox_powershell() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-windows-default-shell-fallback-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // A file that is not a launchable executable must not be selected.
        std::fs::write(dir.join("pwsh.exe"), b"not a PE image").unwrap();
        let path = std::env::join_paths([&dir]).unwrap();

        let invalid = default_windows_pane_shell(Some(path));

        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(invalid, "powershell.exe");
        assert_eq!(default_windows_pane_shell(None), "powershell.exe");
    }

    #[test]
    fn windows_default_pane_shell_rejects_non_executable_pe_images() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-windows-default-shell-invalid-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pwsh = dir.join("pwsh.exe");
        let path = || std::env::join_paths([&dir]).unwrap();

        let truncated_header = {
            let mut bytes = b"MZ".to_vec();
            bytes.resize(0x40, 0);
            bytes[0x3c..0x40].copy_from_slice(&0x50u32.to_le_bytes());
            bytes
        };
        // One declared section, but the file ends before its 40-byte header.
        let truncated_section_table = {
            let mut bytes = windows_test_pe(TEST_MACHINE_AMD64, TEST_EXECUTABLE_IMAGE, 1);
            bytes.truncate(bytes.len() - 1);
            bytes
        };
        let cases: [(&str, Vec<u8>); 7] = [
            ("empty", Vec::new()),
            ("dos signature only", b"MZ".to_vec()),
            ("truncated pe header", truncated_header),
            ("truncated section table", truncated_section_table),
            (
                "dll",
                windows_test_pe(TEST_MACHINE_AMD64, TEST_EXECUTABLE_IMAGE | TEST_DLL, 1),
            ),
            (
                "no executable bit",
                windows_test_pe(TEST_MACHINE_AMD64, 0, 1),
            ),
            (
                "foreign machine",
                windows_test_pe(0x0200, TEST_EXECUTABLE_IMAGE, 1),
            ),
        ];

        for (label, bytes) in cases {
            std::fs::write(&pwsh, &bytes).unwrap();
            assert_eq!(
                default_windows_pane_shell(Some(path())),
                "powershell.exe",
                "case {label:?}"
            );
        }

        std::fs::write(
            &pwsh,
            windows_test_pe(TEST_MACHINE_AMD64, TEST_EXECUTABLE_IMAGE, 0),
        )
        .unwrap();
        assert_eq!(
            default_windows_pane_shell(Some(path())),
            "powershell.exe",
            "case zero sections"
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn windows_executable_machine_compatibility_tracks_native_host() {
        const I386: u16 = 0x014c;
        const AMD64: u16 = 0x8664;
        const ARM64: u16 = 0xaa64;

        assert!(windows_executable_machine_is_compatible(I386, AMD64));
        assert!(windows_executable_machine_is_compatible(AMD64, AMD64));
        assert!(!windows_executable_machine_is_compatible(ARM64, AMD64));
        assert!(windows_executable_machine_is_compatible(I386, ARM64));
        assert!(windows_executable_machine_is_compatible(AMD64, ARM64));
        assert!(windows_executable_machine_is_compatible(ARM64, ARM64));
        assert!(windows_executable_machine_is_compatible(I386, I386));
        assert!(!windows_executable_machine_is_compatible(AMD64, I386));
        assert!(!windows_executable_machine_is_compatible(0x0200, AMD64));
    }

    #[test]
    fn windows_executable_file_rejects_arm64_image_on_amd64_host() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-windows-default-shell-arm64-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pwsh = dir.join("pwsh.exe");
        std::fs::write(&pwsh, windows_test_pe(0xaa64, TEST_EXECUTABLE_IMAGE, 1)).unwrap();

        let on_amd64 = is_windows_executable_file_for_host(&pwsh, 0x8664);
        let on_arm64 = is_windows_executable_file_for_host(&pwsh, 0xaa64);
        let on_x86 = is_windows_executable_file_for_host(&pwsh, 0x014c);

        let _ = std::fs::remove_dir_all(dir);
        assert!(!on_amd64, "x64 Windows cannot launch a pure ARM64 image");
        assert!(on_arm64);
        assert!(!on_x86);
    }

    #[test]
    fn windows_default_pane_shell_skips_invalid_pwsh_candidates() {
        let base = std::env::temp_dir().join(format!(
            "herdr-windows-default-shell-skip-{}",
            std::process::id()
        ));
        let invalid_dir = base.join("invalid");
        let valid_dir = base.join("valid");
        std::fs::create_dir_all(&invalid_dir).unwrap();
        std::fs::create_dir_all(&valid_dir).unwrap();
        std::fs::write(invalid_dir.join("pwsh.exe"), b"MZ").unwrap();
        let pwsh = valid_dir.join("pwsh.exe");
        std::fs::write(
            &pwsh,
            windows_test_pe(TEST_MACHINE_AMD64, TEST_EXECUTABLE_IMAGE, 1),
        )
        .unwrap();
        let path = std::env::join_paths([&invalid_dir, &valid_dir]).unwrap();

        let resolved = default_windows_pane_shell(Some(path));
        let expected = pwsh.into_os_string().into_string().unwrap();

        let _ = std::fs::remove_dir_all(base);
        assert_eq!(resolved, expected);
    }

    #[test]
    fn shell_mode_auto_uses_login_shell_only_on_macos() {
        assert!(shell_mode_uses_login_shell(
            crate::config::ShellModeConfig::Auto,
            ShellLaunchTarget::Macos
        ));
        assert!(!shell_mode_uses_login_shell(
            crate::config::ShellModeConfig::Auto,
            ShellLaunchTarget::OtherUnix
        ));
        assert!(!shell_mode_uses_login_shell(
            crate::config::ShellModeConfig::Auto,
            ShellLaunchTarget::Windows
        ));
        assert!(shell_mode_uses_login_shell(
            crate::config::ShellModeConfig::Login,
            ShellLaunchTarget::OtherUnix
        ));
        assert!(!shell_mode_uses_login_shell(
            crate::config::ShellModeConfig::NonLogin,
            ShellLaunchTarget::Macos
        ));
    }

    #[cfg(unix)]
    #[test]
    fn login_shell_builder_uses_default_prog_with_resolved_shell_env() {
        let cmd = pane_shell_command_builder_for_target(
            PaneShellConfig::new("/bin/sh", crate::config::ShellModeConfig::Login),
            ShellLaunchTarget::OtherUnix,
        )
        .unwrap();
        assert!(cmd.is_default_prog());
        assert_eq!(
            cmd.get_env("SHELL").and_then(std::ffi::OsStr::to_str),
            Some("/bin/sh")
        );
    }

    #[cfg(unix)]
    #[test]
    fn auto_shell_builder_uses_login_shell_on_macos_target() {
        let cmd = pane_shell_command_builder_for_target(
            PaneShellConfig::new("/bin/sh", crate::config::ShellModeConfig::Auto),
            ShellLaunchTarget::Macos,
        )
        .unwrap();
        assert!(cmd.is_default_prog());
        assert_eq!(
            cmd.get_env("SHELL").and_then(std::ffi::OsStr::to_str),
            Some("/bin/sh")
        );
    }

    #[test]
    fn windows_login_shell_builder_launches_configured_shell_with_login_flag() {
        let cmd = pane_shell_command_builder_for_target(
            PaneShellConfig::new("bash.exe", crate::config::ShellModeConfig::Login),
            ShellLaunchTarget::Windows,
        )
        .unwrap();

        assert!(
            !cmd.is_default_prog(),
            "Windows login mode must not fall back to the default program (cmd.exe)"
        );
        assert_eq!(
            cmd.get_argv(),
            &[
                std::ffi::OsString::from("bash.exe"),
                std::ffi::OsString::from("-l"),
            ]
        );
    }

    #[test]
    fn windows_login_shell_builder_launches_native_shells_without_flag() {
        for shell in ["cmd.exe", "C:\\Windows\\System32\\cmd.exe"] {
            let cmd = pane_shell_command_builder_for_target(
                PaneShellConfig::new(shell, crate::config::ShellModeConfig::Login),
                ShellLaunchTarget::Windows,
            )
            .unwrap();

            assert!(!cmd.is_default_prog(), "shell {shell:?}");
            assert_eq!(
                cmd.get_argv(),
                &[std::ffi::OsString::from(shell)],
                "shell {shell:?}"
            );
        }
    }

    #[test]
    fn windows_login_powershell_builder_injects_prompt_cwd_shell_integration() {
        for shell in [
            "powershell.exe",
            "pwsh.exe",
            "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
        ] {
            let cmd = pane_shell_command_builder_for_target(
                PaneShellConfig::new(shell, crate::config::ShellModeConfig::Login),
                ShellLaunchTarget::Windows,
            )
            .unwrap();

            assert_eq!(
                cmd.get_argv(),
                &[
                    std::ffi::OsString::from(shell),
                    std::ffi::OsString::from("-NoExit"),
                    std::ffi::OsString::from("-Command"),
                    std::ffi::OsString::from(WINDOWS_POWERSHELL_SHELL_INTEGRATION_COMMAND),
                ],
                "shell {shell:?}"
            );
        }
    }

    #[test]
    fn windows_login_shell_args_maps_posix_shells_to_login_flag() {
        for shell in [
            "sh",
            "sh.exe",
            "bash",
            "bash.exe",
            "BASH.EXE",
            "zsh",
            "zsh.exe",
            "ksh",
            "dash",
            "ash",
            "mksh",
            "fish",
            "fish.exe",
            "csh",
            "csh.exe",
            "tcsh",
            "tcsh.exe",
            "C:\\Program Files\\Git\\bin\\bash.exe",
        ] {
            assert_eq!(
                windows_login_shell_args(shell),
                &["-l"],
                "shell {shell:?} should get the login flag"
            );
        }
    }

    #[test]
    fn windows_login_shell_args_omits_flag_for_shells_without_login_concept() {
        for shell in [
            "cmd",
            "cmd.exe",
            "powershell",
            "powershell.exe",
            "pwsh",
            "pwsh.exe",
            "nu",
            "nu.exe",
            "C:\\Windows\\System32\\cmd.exe",
        ] {
            assert_eq!(
                windows_login_shell_args(shell),
                &[] as &[&str],
                "shell {shell:?} must not get a login flag"
            );
        }
    }

    #[test]
    fn auto_shell_builder_keeps_direct_shell_on_non_macos_target() {
        let cmd = pane_shell_command_builder_for_target(
            PaneShellConfig::new("/bin/sh", crate::config::ShellModeConfig::Auto),
            ShellLaunchTarget::OtherUnix,
        )
        .unwrap();
        assert!(!cmd.is_default_prog());
        assert_eq!(cmd.get_argv(), &[std::ffi::OsString::from("/bin/sh")]);
    }

    #[test]
    fn windows_powershell_builder_injects_prompt_cwd_shell_integration() {
        for shell in [
            "powershell.exe",
            "pwsh.exe",
            "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
        ] {
            let cmd = pane_shell_command_builder_for_target(
                PaneShellConfig::new(shell, crate::config::ShellModeConfig::NonLogin),
                ShellLaunchTarget::Windows,
            )
            .unwrap();

            assert_eq!(
                cmd.get_argv(),
                &[
                    std::ffi::OsString::from(shell),
                    std::ffi::OsString::from("-NoExit"),
                    std::ffi::OsString::from("-Command"),
                    std::ffi::OsString::from(WINDOWS_POWERSHELL_SHELL_INTEGRATION_COMMAND),
                ]
            );
        }

        let script = WINDOWS_POWERSHELL_SHELL_INTEGRATION_COMMAND;
        let cwd_sync = script
            .find("[Environment]::CurrentDirectory = $loc.ProviderPath")
            .expect("wrapper must synchronize the Win32 process cwd");
        let osc_report = script.find("]9;9;").expect("wrapper must emit OSC 9;9");
        assert!(cwd_sync < osc_report, "cwd sync must precede OSC report");
        assert!(
            script.contains("$global:__HerdrOriginalPrompt = $function:prompt"),
            "must wrap the profile-defined prompt: {script}"
        );
        assert!(
            script.contains("$null -eq $global:__HerdrOriginalPrompt"),
            "wrap must be idempotent for nested sessions: {script}"
        );
        assert!(
            script.contains("'FileSystem'"),
            "must not report non-filesystem provider paths: {script}"
        );
        assert!(
            !script.contains('"'),
            "double quotes corrupt the powershell.exe command-line round-trip: {script}"
        );
        let invoke_original = script
            .find("@(& $global:__HerdrOriginalPrompt)")
            .expect("wrapper must invoke the original prompt");
        let cwd_lookup = script
            .find("$loc =")
            .expect("wrapper must look up the current location");
        assert!(
            invoke_original < cwd_lookup,
            "original prompt must run first or $? is reset before a status-aware prompt reads it: {script}"
        );
    }

    #[test]
    fn windows_non_powershell_builder_launches_plain_shell() {
        let cmd = pane_shell_command_builder_for_target(
            PaneShellConfig::new("cmd.exe", crate::config::ShellModeConfig::NonLogin),
            ShellLaunchTarget::Windows,
        )
        .unwrap();

        assert_eq!(cmd.get_argv(), &[std::ffi::OsString::from("cmd.exe")]);
    }

    #[test]
    fn unix_powershell_builder_launches_plain_shell() {
        let cmd = pane_shell_command_builder_for_target(
            PaneShellConfig::new("pwsh", crate::config::ShellModeConfig::NonLogin),
            ShellLaunchTarget::OtherUnix,
        )
        .unwrap();

        assert_eq!(cmd.get_argv(), &[std::ffi::OsString::from("pwsh")]);
    }

    #[test]
    fn windows_powershell_pane_shell_predicate_requires_windows_and_powershell() {
        for mode in [
            crate::config::ShellModeConfig::NonLogin,
            crate::config::ShellModeConfig::Login,
        ] {
            let pwsh = PaneShellConfig::new("pwsh.exe", mode);
            assert!(
                uses_windows_powershell_pane_shell_for_target(pwsh, ShellLaunchTarget::Windows),
                "mode {mode:?}"
            );
            assert!(!uses_windows_powershell_pane_shell_for_target(
                pwsh,
                ShellLaunchTarget::OtherUnix
            ));
            assert!(!uses_windows_powershell_pane_shell_for_target(
                pwsh,
                ShellLaunchTarget::Macos
            ));
        }
        assert!(!uses_windows_powershell_pane_shell_for_target(
            PaneShellConfig::new("cmd.exe", crate::config::ShellModeConfig::NonLogin),
            ShellLaunchTarget::Windows
        ));
        assert!(!uses_windows_powershell_pane_shell_for_target(
            PaneShellConfig::new("cmd.exe", crate::config::ShellModeConfig::Login),
            ShellLaunchTarget::Windows
        ));
    }

    #[test]
    fn login_shell_builder_rejects_missing_shell_instead_of_falling_back() {
        let err = pane_shell_command_builder_for_target(
            PaneShellConfig::new(
                "/__herdr_missing_shell__",
                crate::config::ShellModeConfig::Login,
            ),
            ShellLaunchTarget::OtherUnix,
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn login_shell_builder_resolves_bare_shell_names_from_path() {
        let _lock = crate::integration::integration_env_lock();
        let base = std::env::temp_dir().join(format!(
            "herdr-login-shell-path-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let shell = bin.join("fake-shell");
        std::fs::write(&shell, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let original_path = std::env::var_os("PATH");
        std::env::set_var("PATH", &bin);

        let cmd = pane_shell_command_builder_for_target(
            PaneShellConfig::new("fake-shell", crate::config::ShellModeConfig::Login),
            ShellLaunchTarget::OtherUnix,
        )
        .unwrap();

        assert!(cmd.is_default_prog());
        assert_eq!(
            cmd.get_env("SHELL").and_then(std::ffi::OsStr::to_str),
            shell.to_str()
        );
        match original_path {
            Some(path) => std::env::set_var("PATH", path),
            None => std::env::remove_var("PATH"),
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn login_shell_resolution_preserves_shell_paths() {
        assert_eq!(resolve_shell_for_login_mode("/bin/sh").unwrap(), "/bin/sh");
    }

    #[test]
    fn non_login_shell_builder_execs_resolved_shell_directly() {
        let cmd = pane_shell_command_builder(PaneShellConfig::new(
            "/bin/sh",
            crate::config::ShellModeConfig::NonLogin,
        ))
        .unwrap();
        assert!(!cmd.is_default_prog());
        assert_eq!(cmd.get_argv(), &[std::ffi::OsString::from("/bin/sh")]);
    }

    #[cfg(unix)]
    #[test]
    fn pane_terminal_identity_overrides_outer_terminal_env() {
        let output = capture_shell_output("printf '%s\\n%s\\n' \"$TERM\" \"$COLORTERM\"", &[]);
        assert_eq!(output, "xterm-256color\ntruecolor\n");
    }

    #[cfg(unix)]
    #[test]
    fn pane_terminal_identity_allows_explicit_override() {
        let output = capture_shell_output(
            "printf '%s\\n%s\\n' \"$TERM\" \"$COLORTERM\"",
            &[("TERM", "vt100"), ("COLORTERM", "24bit")],
        );
        assert_eq!(output, "vt100\n24bit\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn handoff_history_ansi_captures_primary_screen() {
        let runtime =
            PaneRuntime::test_with_scrollback_bytes(40, 5, 4096, b"handoff-primary-history\r\n");

        let history = runtime.handoff_history_ansi().unwrap();

        assert!(history.contains("handoff-primary-history"));
    }

    /// The history is a text dump that drops the blank row the cursor waits on after a full line, so
    /// the next output joined the last line: `tick 25tick 26`.
    /// fork issue 180
    #[cfg(unix)]
    #[tokio::test]
    async fn handoff_history_keeps_the_line_break_before_the_cursor() {
        let old = PaneRuntime::test_with_scrollback_bytes(40, 6, 4096, b"tick 24\r\ntick 25\r\n");
        let history = old.handoff_history_ansi().unwrap();

        let mut replayed = history.into_bytes();
        replayed.extend_from_slice(b"tick 26\r\n");
        let new = PaneRuntime::test_with_scrollback_bytes(40, 6, 4096, &replayed);

        assert_eq!(
            new.terminal.recent_unwrapped_text_snapshot(10).text,
            "tick 24\ntick 25\ntick 26"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn handoff_history_leaves_a_cursor_on_its_line_where_it_is() {
        let old = PaneRuntime::test_with_scrollback_bytes(40, 6, 4096, b"one\r\n$ ");
        let history = old.handoff_history_ansi().unwrap();

        let mut replayed = history.into_bytes();
        replayed.extend_from_slice(b"ls\r\n");
        let new = PaneRuntime::test_with_scrollback_bytes(40, 6, 4096, &replayed);

        assert_eq!(
            new.terminal.recent_unwrapped_text_snapshot(10).text,
            "one\n$ ls"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn handoff_history_keeps_a_cursor_that_is_several_blank_rows_down() {
        let old = PaneRuntime::test_with_scrollback_bytes(40, 6, 4096, b"top\r\n\r\n\r\n");
        let history = old.handoff_history_ansi().unwrap();

        let mut replayed = history.into_bytes();
        replayed.extend_from_slice(b"next");
        let new = PaneRuntime::test_with_scrollback_bytes(40, 6, 4096, &replayed);

        assert_eq!(
            new.terminal.recent_unwrapped_text_snapshot(10).text,
            "top\n\n\nnext"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn handoff_history_ansi_skips_alternate_screen() {
        let runtime = PaneRuntime::test_with_scrollback_bytes(
            40,
            5,
            4096,
            b"primary\r\n\x1b[?1049halt-screen",
        );

        assert!(runtime.handoff_history_ansi().is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ended_handoff_keeps_persistence_cwd_when_pid_is_reused() {
        let (runtime, _rx) = PaneRuntime::test_with_channel(80, 24);
        assert!(runtime.child_wait_completed.is_none());
        let saved = std::env::temp_dir().join("saved-handoff-cwd");
        *runtime.persistence_cwd.lock().unwrap() = Some(saved.clone());
        // A different live process now owns the imported shell's numeric PID.
        runtime
            .child_pid
            .store(std::process::id(), Ordering::Release);
        runtime.cwd_process_exited.store(true, Ordering::Release);
        assert_eq!(runtime.cwd_for_persistence(), Some(saved));
        *runtime.persistence_cwd.lock().unwrap() = None;
        assert_eq!(runtime.cwd_for_persistence(), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn handoff_runtime_state_captures_terminal_input_and_title_state() {
        let runtime = PaneRuntime::test_with_screen_bytes(
            80,
            24,
            b"\x1b[>5u\x1b[>4;2m\x1b[?1h\x1b[?2004h\x1b[?1004h\x1b[?1002h\x1b[?1006h\x1b[?2031h",
        );

        runtime.test_process_pty_bytes("\x1b]2;✳ 修复🙂标题\x1b\\".as_bytes());
        runtime.terminal.clear_agent_osc_state();
        assert_eq!(runtime.agent_osc_title(), "");
        let pane = runtime.handoff_runtime_state(12);

        assert_eq!(pane.keyboard_protocol_flags, 5);
        assert_eq!(pane.terminal_title.as_deref(), Some("✳ 修复🙂标题"));
        assert_eq!(
            pane.input_state,
            Some(InputState {
                alternate_screen: false,
                application_cursor: true,
                bracketed_paste: true,
                focus_reporting: true,
                mouse_protocol_mode: crate::input::MouseProtocolMode::ButtonMotion,
                mouse_protocol_encoding: crate::input::MouseProtocolEncoding::Sgr,
                mouse_alternate_scroll: true,
                modify_other_keys: true,
                color_scheme_reporting: true,
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn truncate_handoff_history_keeps_recent_utf8_boundary() {
        let history = format!("old\n{}\nrecent\n", "é".repeat(8));

        let truncated = truncate_handoff_history(history, 20);

        assert_eq!(truncated, "recent\n");
        assert!(truncated.is_char_boundary(0));
    }

    #[cfg(unix)]
    #[test]
    fn truncate_handoff_history_drops_partial_long_line() {
        let history = format!("old\n{}", "x".repeat(64));

        let truncated = truncate_handoff_history(history, 12);

        assert!(truncated.is_empty());
    }

    #[tokio::test]
    async fn compression_permit_survives_an_aborted_async_waiter() {
        let semaphore = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = semaphore.clone().acquire_owned().await.unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let handle = spawn_blocking_with_compression_permit(permit, move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv();
        });
        started_rx.await.unwrap();

        handle.abort();
        assert!(semaphore.clone().try_acquire_owned().is_err());

        release_tx.send(()).unwrap();
        handle.await.unwrap();
        assert!(semaphore.try_acquire_owned().is_ok());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn compression_task_rechecks_history_after_a_read() {
        let suffix = "x".repeat(66);
        let history = (1..=2_000)
            .map(|line| format!("{line:05} {suffix}\r\n"))
            .collect::<String>();
        let runtime =
            PaneRuntime::test_with_scrollback_bytes(80, 24, 20_000_000, history.as_bytes());

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while runtime.compression.completed_passes() == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let completed_before_read = runtime.compression.completed_passes();

        let snapshot = runtime.recent_unwrapped_text_snapshot(usize::MAX);
        assert!(snapshot.text.contains("00001 "));
        assert!(snapshot.text.contains("02000 "));

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while runtime.compression.completed_passes() == completed_before_read {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn compressed_scrollback_survives_shrink_and_grow_resize() {
        let suffix = "x".repeat(66);
        let history = (1..=2_000)
            .map(|line| format!("{line:05} {suffix}\r\n"))
            .collect::<String>();
        let runtime =
            PaneRuntime::test_with_scrollback_bytes(80, 45, 20_000_000, history.as_bytes());

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while runtime.compression.completed_passes() == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        runtime.resize(21, 80, 0, 0);
        let completed_after_shrink = runtime.compression.completed_passes();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while runtime.compression.completed_passes() == completed_after_shrink {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        runtime.resize(45, 80, 0, 0);

        assert_eq!(runtime.current_size(), (45, 80));
        assert_eq!(runtime.terminal_dimensions(), Some((80, 45)));
        assert_eq!(runtime.scroll_metrics().unwrap().viewport_rows, 45);
        let snapshot = runtime.recent_unwrapped_text_snapshot(usize::MAX);
        assert!(snapshot.text.contains("00001 "));
        assert!(snapshot.text.contains("02000 "));
    }

    #[tokio::test]
    async fn cwd_prefers_the_shell_s_own_report_then_the_resolved_directory() {
        let (tx, _rx) = mpsc::channel(4);
        let (resize_tx, _resize_rx) = watch::channel((80, 24, 0, 0));
        let terminal = crate::ghostty::Terminal::new(80, 24, 0).unwrap();
        let terminal = Arc::new(PaneTerminal::new(
            GhosttyPaneTerminal::new(terminal, tx.clone()).unwrap(),
        ));
        let compression = TerminalCompressionTask::spawn(PaneId::from_raw(0), terminal.clone());
        let runtime = PaneRuntime {
            self_reported_agent_active: Arc::new(AtomicBool::new(false)),
            managed_start_probe_window: Arc::new(Mutex::new(None)),
            pane_id: PaneId::from_raw(0),
            terminal,
            compression,
            io: PaneIo::TestChannel {
                sender: tx,
                resize_tx,
            },
            current_size: GridSize::new((80, 24, 0, 0)),
            // No child process, so the direct-child fallback cannot answer and
            // the precedence being asserted is the only thing in play.
            child_pid: Arc::new(AtomicU32::new(0)),
            program: None,
            agent_program: Arc::new(Mutex::new(None)),
            #[cfg(unix)]
            nested_agent_process_group_id: Arc::new(AtomicU32::new(0)),
            reported_cwd: Arc::new(Mutex::new(None)),
            persistence_cwd: Arc::new(Mutex::new(None)),
            cwd_process_exited: Arc::new(AtomicBool::new(false)),
            resolved_cwd: Arc::new(Mutex::new(None)),
            child_wait_completed: None,
            kitty_keyboard_flags: Arc::new(AtomicU16::new(0)),
            content_seq: Arc::new(AtomicU64::new(0)),
            content_write_lock: Arc::new(Mutex::new(())),
            detection_content_seq: Arc::new(AtomicU64::new(0)),
            detection_authority: Arc::new(AtomicU8::new(DetectionAuthority::Process as u8)),
            detect_reset_notify: Arc::new(Notify::new()),
            pending_release: Arc::new(Mutex::new(None)),
            preserve_processes_on_drop: true,
            input: Arc::default(),
            detect_handle: Some(tokio::spawn(async {}).abort_handle()),
        };

        assert_eq!(runtime.cwd(), None);

        *runtime.resolved_cwd.lock().unwrap() = Some(std::path::PathBuf::from("/resolved"));
        assert_eq!(
            runtime.cwd(),
            Some(std::path::PathBuf::from("/resolved")),
            "the resolved directory answers when the shell has reported nothing"
        );

        *runtime.reported_cwd.lock().unwrap() = Some(std::path::PathBuf::from("/reported"));
        assert_eq!(
            runtime.cwd(),
            Some(std::path::PathBuf::from("/reported")),
            "the shell's own claim outranks anything inferred from the process table"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn follow_cwd_uses_the_pane_directory_when_its_own_child_holds_the_foreground() {
        let (tx, _rx) = mpsc::channel(4);
        let (resize_tx, _resize_rx) = watch::channel((80, 24, 0, 0));
        let terminal = crate::ghostty::Terminal::new(80, 24, 0).unwrap();
        let terminal = Arc::new(PaneTerminal::new(
            GhosttyPaneTerminal::new(terminal, tx.clone()).unwrap(),
        ));
        let compression = TerminalCompressionTask::spawn(PaneId::from_raw(0), terminal.clone());
        let runtime = PaneRuntime {
            program: None,
            agent_program: Arc::new(Mutex::new(None)),
            self_reported_agent_active: Arc::new(AtomicBool::new(false)),
            managed_start_probe_window: Arc::new(Mutex::new(None)),
            pane_id: PaneId::from_raw(0),
            terminal,
            compression,
            io: PaneIo::TestChannel {
                sender: tx,
                resize_tx,
            },
            current_size: GridSize::new((80, 24, 0, 0)),
            child_pid: Arc::new(AtomicU32::new(0)),
            nested_agent_process_group_id: Arc::new(AtomicU32::new(0)),
            reported_cwd: Arc::new(Mutex::new(None)),
            persistence_cwd: Arc::new(Mutex::new(None)),
            cwd_process_exited: Arc::new(AtomicBool::new(false)),
            resolved_cwd: Arc::new(Mutex::new(Some(std::path::PathBuf::from("/resolved")))),
            child_wait_completed: None,
            kitty_keyboard_flags: Arc::new(AtomicU16::new(0)),
            content_seq: Arc::new(AtomicU64::new(0)),
            content_write_lock: Arc::new(Mutex::new(())),
            detection_content_seq: Arc::new(AtomicU64::new(0)),
            detection_authority: Arc::new(AtomicU8::new(DetectionAuthority::Process as u8)),
            detect_reset_notify: Arc::new(Notify::new()),
            pending_release: Arc::new(Mutex::new(None)),
            preserve_processes_on_drop: true,
            input: Arc::default(),
            detect_handle: Some(tokio::spawn(async {}).abort_handle()),
        };

        // A test runtime has no PTY, so no foreground group is reported: the
        // "nothing is running in front" case, where a wrapper's own frozen
        // directory must not outrank the resolved one.
        assert_eq!(
            runtime.follow_cwd(),
            Some(std::path::PathBuf::from("/resolved")),
            "a pane with nothing running seeds new panes from its own directory"
        );
    }

    #[tokio::test]
    async fn focus_events_are_forwarded_when_enabled() {
        let (tx, mut rx) = mpsc::channel(4);
        let (resize_tx, _resize_rx) = watch::channel((80, 24, 0, 0));
        let mut terminal = crate::ghostty::Terminal::new(80, 24, 0).unwrap();
        terminal
            .mode_set(crate::ghostty::MODE_FOCUS_EVENT, true)
            .unwrap();
        let pane_id = PaneId::from_raw(0);
        let terminal = Arc::new(PaneTerminal::new(
            GhosttyPaneTerminal::new(terminal, tx.clone()).unwrap(),
        ));
        let compression = TerminalCompressionTask::spawn(pane_id, terminal.clone());
        let runtime = PaneRuntime {
            program: None,
            agent_program: Arc::new(Mutex::new(None)),
            self_reported_agent_active: Arc::new(AtomicBool::new(false)),
            managed_start_probe_window: Arc::new(Mutex::new(None)),
            cwd_process_exited: Arc::new(AtomicBool::new(false)),
            persistence_cwd: Arc::new(Mutex::new(None)),
            pane_id,
            terminal,
            io: PaneIo::TestChannel {
                sender: tx,
                resize_tx,
            },
            current_size: GridSize::new((80, 24, 0, 0)),
            child_pid: Arc::new(AtomicU32::new(0)),
            #[cfg(unix)]
            nested_agent_process_group_id: Arc::new(AtomicU32::new(0)),
            reported_cwd: Arc::new(Mutex::new(None)),
            resolved_cwd: Arc::new(Mutex::new(None)),
            child_wait_completed: None,
            kitty_keyboard_flags: Arc::new(AtomicU16::new(0)),
            content_seq: Arc::new(AtomicU64::new(0)),
            content_write_lock: Arc::new(Mutex::new(())),
            detection_content_seq: Arc::new(AtomicU64::new(0)),
            detection_authority: Arc::new(AtomicU8::new(DetectionAuthority::Process as u8)),
            detect_reset_notify: Arc::new(Notify::new()),
            pending_release: Arc::new(Mutex::new(None)),
            preserve_processes_on_drop: true,
            compression,
            input: Arc::default(),
            detect_handle: Some(tokio::spawn(async {}).abort_handle()),
        };

        assert!(runtime.try_send_focus_event(crate::ghostty::FocusEvent::Gained));
        assert_eq!(rx.recv().await.unwrap(), Bytes::from_static(b"\x1b[I"));
    }

    #[tokio::test]
    async fn focus_events_are_suppressed_when_disabled() {
        let (tx, mut rx) = mpsc::channel(4);
        let (resize_tx, _resize_rx) = watch::channel((80, 24, 0, 0));
        let terminal = crate::ghostty::Terminal::new(80, 24, 0).unwrap();
        let pane_id = PaneId::from_raw(0);
        let terminal = Arc::new(PaneTerminal::new(
            GhosttyPaneTerminal::new(terminal, tx.clone()).unwrap(),
        ));
        let compression = TerminalCompressionTask::spawn(pane_id, terminal.clone());
        let runtime = PaneRuntime {
            program: None,
            agent_program: Arc::new(Mutex::new(None)),
            self_reported_agent_active: Arc::new(AtomicBool::new(false)),
            managed_start_probe_window: Arc::new(Mutex::new(None)),
            cwd_process_exited: Arc::new(AtomicBool::new(false)),
            persistence_cwd: Arc::new(Mutex::new(None)),
            pane_id,
            terminal,
            io: PaneIo::TestChannel {
                sender: tx,
                resize_tx,
            },
            current_size: GridSize::new((80, 24, 0, 0)),
            child_pid: Arc::new(AtomicU32::new(0)),
            #[cfg(unix)]
            nested_agent_process_group_id: Arc::new(AtomicU32::new(0)),
            reported_cwd: Arc::new(Mutex::new(None)),
            resolved_cwd: Arc::new(Mutex::new(None)),
            child_wait_completed: None,
            kitty_keyboard_flags: Arc::new(AtomicU16::new(0)),
            content_seq: Arc::new(AtomicU64::new(0)),
            content_write_lock: Arc::new(Mutex::new(())),
            detection_content_seq: Arc::new(AtomicU64::new(0)),
            detection_authority: Arc::new(AtomicU8::new(DetectionAuthority::Process as u8)),
            detect_reset_notify: Arc::new(Notify::new()),
            pending_release: Arc::new(Mutex::new(None)),
            preserve_processes_on_drop: true,
            compression,
            input: Arc::default(),
            detect_handle: Some(tokio::spawn(async {}).abort_handle()),
        };

        assert!(!runtime.try_send_focus_event(crate::ghostty::FocusEvent::Gained));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), rx.recv())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn subscribed_idle_child_receives_color_scheme_transition() {
        let (runtime, mut rx) = PaneRuntime::test_with_channel(80, 24);
        runtime.apply_host_terminal_appearance(Some(crate::terminal_theme::HostAppearance::Dark));
        runtime.test_process_pty_bytes(b"\x1b[?2031h");

        runtime.apply_host_terminal_appearance(Some(crate::terminal_theme::HostAppearance::Light));

        assert_eq!(rx.recv().await, Some(Bytes::from_static(b"\x1b[?997;2n")));
    }

    #[test]
    fn foreground_shell_reports_process_exit_before_clearing_agent() {
        assert_eq!(
            foreground_shell_agent_action(
                Some(Agent::Codex),
                None,
                true,
                false,
                AgentJobStatus::Unknown
            ),
            ForegroundShellAgentAction::ReportProcessExit
        );
        assert_eq!(
            foreground_shell_agent_action(
                Some(Agent::Codex),
                None,
                true,
                true,
                AgentJobStatus::Unknown
            ),
            ForegroundShellAgentAction::ClearAgent
        );
    }

    #[test]
    fn same_agent_after_reported_exit_is_a_replacement_process() {
        assert_eq!(
            foreground_shell_agent_action(
                Some(Agent::Pi),
                Some(Agent::Pi),
                false,
                true,
                AgentJobStatus::Unknown
            ),
            ForegroundShellAgentAction::ReportReplacementProcess
        );
    }

    #[cfg(unix)]
    #[test]
    fn agent_process_group_follows_the_job_the_agent_was_found_in() {
        let outer = crate::platform::ForegroundJob {
            process_group_id: 100,
            processes: vec![foreground_process(100, "atuin")],
        };
        let nested = crate::platform::ForegroundJob {
            process_group_id: 200,
            processes: vec![foreground_process(200, "claude")],
        };
        let wrapped = nested_process_probe_result(
            &outer,
            150,
            &nested,
            1,
            (Agent::Claude, "claude".into(), 200),
        );
        assert_eq!(wrapped.agent_process_group(), Some((Agent::Claude, 200)));

        let direct = process_probe_result(&nested, 1, (Agent::Claude, "claude".into(), 200));
        assert_eq!(direct.agent_process_group(), Some((Agent::Claude, 200)));
    }

    #[test]
    fn unknown_non_shell_foreground_job_is_not_immediate_clear_signal() {
        assert_eq!(
            foreground_shell_agent_action(
                Some(Agent::Claude),
                None,
                false,
                false,
                AgentJobStatus::Unknown
            ),
            ForegroundShellAgentAction::ObserveProbe
        );
    }

    #[tokio::test]
    async fn first_agent_acquisition_keeps_osc_evidence_replacement_clears_it() {
        let runtime = PaneRuntime::test_with_screen_bytes(80, 24, b"");
        runtime.test_process_pty_bytes(b"\x1b]2;startup title\x1b\\\x1b]9;4;1;\x1b\\");

        clear_osc_evidence_for_agent_transition(&runtime.terminal, None);
        assert_eq!(runtime.agent_osc_title(), "startup title");
        assert_eq!(runtime.agent_osc_progress(), "4;1;");

        clear_osc_evidence_for_agent_transition(&runtime.terminal, Some(Agent::Claude));
        assert_eq!(runtime.agent_osc_title(), "");
        assert_eq!(runtime.agent_osc_progress(), "");
    }

    #[test]
    fn shell_in_front_of_a_live_agent_job_holds_the_agent() {
        for foreground_is_pane_shell in [true, false] {
            assert_eq!(
                foreground_shell_agent_action(
                    Some(Agent::Claude),
                    None,
                    foreground_is_pane_shell,
                    false,
                    AgentJobStatus::Background
                ),
                ForegroundShellAgentAction::HoldBackgroundAgent
            );
        }
    }

    #[test]
    fn held_agent_job_exit_is_reported_behind_any_foreground_job() {
        for foreground_is_pane_shell in [true, false] {
            assert_eq!(
                foreground_shell_agent_action(
                    Some(Agent::Pi),
                    None,
                    foreground_is_pane_shell,
                    false,
                    AgentJobStatus::ExitedInBackground
                ),
                ForegroundShellAgentAction::ReportProcessExit
            );
        }
    }

    /// Drives `observe_foreground_agent` the way the detection loops do, against
    /// a fake process table of `pid -> (start token, process group)`.
    mod held_agent {
        use super::*;
        use std::cell::RefCell;
        use std::collections::HashMap;

        pub(super) const SHELL: u32 = 10;
        pub(super) const WRAPPER_JOB: u32 = 20;
        pub(super) const AGENT_PID: u32 = 21;
        const AGENT_START: u64 = 7_000;

        #[derive(Default)]
        pub(super) struct FakeProcesses(RefCell<HashMap<u32, (u64, u32)>>);

        impl FakeProcesses {
            pub(super) fn spawn(&self, pid: u32, start_token: u64, group: u32) {
                self.0.borrow_mut().insert(pid, (start_token, group));
            }

            pub(super) fn exit(&self, pid: u32) {
                self.0.borrow_mut().remove(&pid);
            }
        }

        impl AgentProcessLiveness for FakeProcesses {
            fn start_token(&self, pid: u32) -> Option<u64> {
                self.0
                    .borrow()
                    .get(&pid)
                    .map(|(start_token, _)| *start_token)
            }

            fn live_process_group(
                &self,
                shell_pid: u32,
                pid: u32,
                start_token: u64,
            ) -> Option<u32> {
                assert_eq!(shell_pid, SHELL);
                self.0
                    .borrow()
                    .get(&pid)
                    .filter(|(token, _)| *token == start_token)
                    .map(|(_, group)| *group)
            }
        }

        pub(super) struct Pane {
            pub(super) presence: AgentDetectionPresence,
            pub(super) job: AgentJobTracker,
            pub(super) processes: FakeProcesses,
            pending_clear: bool,
            exit_reported: bool,
        }

        impl Pane {
            /// An agent process `AGENT_PID` under a wrapper that leads its job.
            pub(super) fn with_agent(agent: Agent) -> Self {
                let processes = FakeProcesses::default();
                processes.spawn(WRAPPER_JOB, 6_000, WRAPPER_JOB);
                processes.spawn(AGENT_PID, AGENT_START, WRAPPER_JOB);
                let mut pane = Self {
                    presence: AgentDetectionPresence::from_agent(None),
                    job: AgentJobTracker::default(),
                    processes,
                    pending_clear: false,
                    exit_reported: false,
                };
                let (_, acquired) = pane.probe(Some(agent), WRAPPER_JOB);
                assert!(acquired);
                pane
            }

            pub(super) fn probe(
                &mut self,
                agent: Option<Agent>,
                foreground_group: u32,
            ) -> (ForegroundShellAgentAction, bool) {
                self.probe_process(agent, AGENT_PID, foreground_group)
            }

            pub(super) fn probe_process(
                &mut self,
                agent: Option<Agent>,
                agent_pid: u32,
                foreground_group: u32,
            ) -> (ForegroundShellAgentAction, bool) {
                let result = observe_foreground_agent(
                    &mut self.presence,
                    &mut self.job,
                    &mut self.pending_clear,
                    &mut self.exit_reported,
                    ForegroundAgentObservation {
                        shell_pid: SHELL,
                        agent,
                        agent_pid: agent.map(|_| agent_pid),
                        process_group_id: Some(foreground_group),
                        foreground_is_pane_shell: foreground_group == SHELL,
                    },
                    &self.processes,
                    PaneId::from_raw(1),
                );
                // The loop publishes the pending exit before the next probe.
                if self.pending_clear {
                    self.exit_reported = true;
                }
                result
            }

            pub(super) fn assert_held_while_shell_in_front(&mut self) {
                for _ in 0..(AGENT_MISS_CONFIRMATION_ATTEMPTS + 2) {
                    assert_eq!(
                        self.probe(None, SHELL),
                        (ForegroundShellAgentAction::HoldBackgroundAgent, false)
                    );
                }
                assert!(self.job.in_background());
            }

            pub(super) fn assert_exit_reported_then_cleared(&mut self) {
                assert_eq!(
                    self.probe(None, SHELL),
                    (ForegroundShellAgentAction::ReportProcessExit, false)
                );
                assert_eq!(
                    self.probe(None, SHELL),
                    (ForegroundShellAgentAction::ClearAgent, true)
                );
                assert_eq!(self.presence.current_agent(), None);
                assert!(!self.job.in_background());
            }
        }
    }

    #[test]
    fn suspend_command_and_resume_publish_no_agent_transition() {
        let mut pane = held_agent::Pane::with_agent(Agent::Claude);

        // ctrl-z: the shell is in front, the stopped agent is alive.
        pane.assert_held_while_shell_in_front();
        // A plain command runs in front of the stopped agent.
        for _ in 0..(AGENT_MISS_CONFIRMATION_ATTEMPTS + 2) {
            assert_eq!(
                pane.probe(None, 30),
                (ForegroundShellAgentAction::HoldBackgroundAgent, false)
            );
        }
        // fg: the same agent is back in front.
        assert_eq!(
            pane.probe(Some(Agent::Claude), held_agent::WRAPPER_JOB),
            (ForegroundShellAgentAction::ObserveProbe, false)
        );
        assert_eq!(pane.presence.current_agent(), Some(Agent::Claude));
        assert!(!pane.job.in_background());

        // A real exit afterwards still reports and clears.
        pane.processes.exit(held_agent::AGENT_PID);
        pane.processes.exit(held_agent::WRAPPER_JOB);
        pane.assert_exit_reported_then_cleared();
    }

    #[test]
    fn agent_killed_while_suspended_reports_its_exit() {
        let mut pane = held_agent::Pane::with_agent(Agent::Pi);
        pane.assert_held_while_shell_in_front();

        // `kill -9 %1`: the whole stopped job is gone.
        pane.processes.exit(held_agent::AGENT_PID);
        pane.processes.exit(held_agent::WRAPPER_JOB);

        pane.assert_exit_reported_then_cleared();
    }

    #[test]
    fn held_agent_exit_is_reported_while_its_wrapper_survives() {
        let mut pane = held_agent::Pane::with_agent(Agent::Pi);
        pane.assert_held_while_shell_in_front();

        // The agent dies; the wrapper that leads its job lives on.
        pane.processes.exit(held_agent::AGENT_PID);

        pane.assert_exit_reported_then_cleared();
    }

    #[test]
    fn held_agent_pid_reused_by_another_process_reports_exit() {
        let mut pane = held_agent::Pane::with_agent(Agent::Claude);
        pane.assert_held_while_shell_in_front();

        // The agent exits and an unrelated process in the same job gets its pid.
        pane.processes.exit(held_agent::AGENT_PID);
        pane.processes
            .spawn(held_agent::AGENT_PID, 9_000, held_agent::WRAPPER_JOB);

        pane.assert_exit_reported_then_cleared();
    }

    #[test]
    fn same_kind_agent_started_in_front_of_a_held_one_replaces_it() {
        let mut pane = held_agent::Pane::with_agent(Agent::Claude);
        pane.assert_held_while_shell_in_front();

        // A second Claude starts in front of the suspended one.
        pane.processes.spawn(31, 9_000, 30);
        assert_eq!(
            pane.probe_process(Some(Agent::Claude), 31, 30),
            (ForegroundShellAgentAction::ReportProcessExit, false)
        );
        assert_eq!(
            pane.probe_process(Some(Agent::Claude), 31, 30),
            (ForegroundShellAgentAction::ReportReplacementProcess, true)
        );
        assert!(!pane.job.in_background());
    }

    #[test]
    fn same_kind_agent_reusing_the_held_pid_replaces_it() {
        let mut pane = held_agent::Pane::with_agent(Agent::Claude);
        pane.assert_held_while_shell_in_front();

        pane.processes.exit(held_agent::AGENT_PID);
        pane.processes.spawn(held_agent::AGENT_PID, 9_000, 30);

        assert_eq!(
            pane.probe(Some(Agent::Claude), 30),
            (ForegroundShellAgentAction::ReportProcessExit, false)
        );
        assert_eq!(
            pane.probe(Some(Agent::Claude), 30),
            (ForegroundShellAgentAction::ReportReplacementProcess, true)
        );
    }

    #[test]
    fn held_agent_under_hook_authority_is_reprobed_on_the_identified_cadence() {
        let mut pane = held_agent::Pane::with_agent(Agent::Pi);
        pane.assert_held_while_shell_in_front();
        pane.processes.exit(held_agent::AGENT_PID);
        pane.processes.exit(held_agent::WRAPPER_JOB);

        // Detection ticks every 300 ms; lifecycle hooks own the pane, and the
        // foreground group stays the shell's, so only the cadence can probe.
        let tick = std::time::Duration::from_millis(300);
        let mut since_check = std::time::Duration::ZERO;
        loop {
            since_check += tick;
            assert!(
                since_check <= PROCESS_RECHECK_IDENTIFIED + tick,
                "never reprobed"
            );
            let input = ProcessProbeInput {
                current_agent: pane.presence.current_agent(),
                foreground_pgid: Some(held_agent::SHELL),
                last_foreground_pgid: Some(held_agent::SHELL),
                elapsed_since_process_check: since_check,
                ..process_probe_input()
            };
            if should_check_foreground_process(true, pane.job.in_background(), input) {
                break;
            }
        }

        assert!(since_check >= PROCESS_RECHECK_IDENTIFIED);
        pane.assert_exit_reported_then_cleared();
    }

    #[test]
    fn reported_process_exit_clears_before_unknown_foreground_probe() {
        assert_eq!(
            foreground_shell_agent_action(
                Some(Agent::Claude),
                None,
                false,
                true,
                AgentJobStatus::Unknown
            ),
            ForegroundShellAgentAction::ClearAgent
        );
    }

    #[test]
    fn foreground_agent_job_is_not_clear_signal() {
        assert_eq!(
            foreground_shell_agent_action(
                Some(Agent::Claude),
                Some(Agent::OpenCode),
                true,
                false,
                AgentJobStatus::Unknown
            ),
            ForegroundShellAgentAction::ObserveProbe
        );
    }

    /// Nested lookup for a pane that is not behind a PTY wrapper.
    fn no_nested_job(_pid: u32) -> Option<(u32, crate::platform::ForegroundJob)> {
        None
    }

    fn foreground_process(pid: u32, name: &str) -> crate::platform::ForegroundProcess {
        crate::platform::ForegroundProcess {
            pid,
            name: name.to_string(),
            argv0: None,
            argv: None,
            cmdline: None,
        }
    }

    #[test]
    fn foreground_agent_hint_accepts_pane_shell_environment() {
        let job = crate::platform::ForegroundJob {
            process_group_id: 42,
            processes: vec![foreground_process(42, "bash")],
        };

        assert_eq!(
            agent_hint_for_foreground_job_members(&job, |pid| {
                (pid == 42).then_some(Agent::Claude)
            }),
            Some((Agent::Claude, 42))
        );
    }

    #[test]
    fn foreground_agent_hint_accepts_non_leader_foreground_process_environment() {
        let job = crate::platform::ForegroundJob {
            process_group_id: 99,
            processes: vec![
                foreground_process(99, "fence"),
                foreground_process(100, "pi"),
            ],
        };

        assert_eq!(
            agent_hint_for_foreground_job_members(&job, |pid| {
                (pid == 100).then_some(Agent::Codex)
            }),
            Some((Agent::Codex, 100))
        );
    }

    #[test]
    fn foreground_agent_hint_wins_over_process_name_detection() {
        let job = crate::platform::ForegroundJob {
            process_group_id: 99,
            processes: vec![foreground_process(99, "codex")],
        };

        let result = probe_foreground_process_from_jobs(
            42,
            Some(99),
            Some(job),
            || None,
            no_nested_job,
            |pid| (pid == 99).then_some(Agent::Claude),
        );

        assert_eq!(result.agent, Some(Agent::Claude));
        assert_eq!(result.process_name.as_deref(), Some("claude"));
    }

    #[test]
    fn foreground_agent_hint_on_inherited_child_environment_is_authoritative() {
        let job = crate::platform::ForegroundJob {
            process_group_id: 99,
            processes: vec![foreground_process(99, "vim")],
        };

        let result = probe_foreground_process_from_jobs(
            42,
            Some(99),
            None,
            || Some(job),
            no_nested_job,
            |pid| (pid == 99).then_some(Agent::Claude),
        );

        assert_eq!(result.agent, Some(Agent::Claude));
        assert_eq!(result.process_name.as_deref(), Some("claude"));
    }

    #[test]
    fn non_leader_agent_hint_does_not_override_identifiable_leader() {
        let job = crate::platform::ForegroundJob {
            process_group_id: 99,
            processes: vec![
                foreground_process(99, "codex"),
                foreground_process(100, "vim"),
            ],
        };

        let result = probe_foreground_process_from_jobs(
            42,
            Some(99),
            None,
            || Some(job),
            no_nested_job,
            |pid| (pid == 100).then_some(Agent::Claude),
        );

        assert_eq!(result.agent, Some(Agent::Codex));
        assert_eq!(result.agent_pid, Some(99));
        assert_eq!(result.process_name.as_deref(), Some("codex"));
    }

    #[test]
    fn probe_reports_the_agent_process_behind_an_unrecognized_job_leader() {
        let job = crate::platform::ForegroundJob {
            process_group_id: 99,
            processes: vec![
                foreground_process(99, "some_wrapper"),
                foreground_process(100, "claude"),
            ],
        };

        let result = probe_foreground_process_from_jobs(
            42,
            Some(99),
            None,
            || Some(job),
            no_nested_job,
            |_| None,
        );

        assert_eq!(result.agent, Some(Agent::Claude));
        assert_eq!(result.agent_pid, Some(100));
        assert_eq!(result.process_group_id, Some(99));
    }

    #[test]
    fn non_leader_agent_hint_wins_when_leader_is_unidentified() {
        let job = crate::platform::ForegroundJob {
            process_group_id: 99,
            processes: vec![
                foreground_process(99, "some_vm"),
                foreground_process(100, "vim"),
            ],
        };

        let result = probe_foreground_process_from_jobs(
            42,
            Some(99),
            None,
            || Some(job),
            no_nested_job,
            |pid| (pid == 100).then_some(Agent::Claude),
        );

        assert_eq!(result.agent, Some(Agent::Claude));
        assert_eq!(result.process_name.as_deref(), Some("claude"));
    }

    /// The wrapper's child that owns the nested PTY in `wrapped_pane_probe`.
    const WRAPPED_SHELL_PID: u32 = 150;

    /// A pane whose PTY carries only `leader_name`, with `nested` one PTY down.
    fn wrapped_pane_probe(
        leader_name: &str,
        nested: Option<crate::platform::ForegroundJob>,
        nested_lookups: &std::cell::Cell<u32>,
    ) -> ProcessProbeResult {
        let job = crate::platform::ForegroundJob {
            process_group_id: 42,
            processes: vec![foreground_process(42, leader_name)],
        };

        probe_foreground_process_from_jobs(
            42,
            Some(42),
            None,
            || Some(job),
            |pid| {
                nested_lookups.set(nested_lookups.get() + 1);
                assert_eq!(pid, 42, "the descent starts from the process group leader");
                nested.map(|job| (WRAPPED_SHELL_PID, job))
            },
            |_| None,
        )
    }

    #[test]
    fn recognized_wrapper_identifies_the_agent_in_the_pty_it_owns() {
        let lookups = std::cell::Cell::new(0);
        let nested = crate::platform::ForegroundJob {
            process_group_id: 200,
            processes: vec![foreground_process(200, "claude")],
        };

        let result = wrapped_pane_probe("atuin", Some(nested), &lookups);

        assert_eq!(result.agent, Some(Agent::Claude));
        assert_eq!(result.process_name.as_deref(), Some("claude"));
        assert_eq!(lookups.get(), 1);
        // The pane's own group stays the tracked one; the nested group never
        // appears on the pane's PTY.
        assert_eq!(result.process_group_id, Some(42));
        assert!(!result.foreground_is_pane_shell);
    }

    // Fork issue 295: the idle move found no agent process behind atuin, so
    // every wrapped agent pane was refused as foreign. The agent is the one
    // named `claude`, not the MCP server or listener in its group, and not
    // the version string macOS reports as its name.
    #[test]
    fn a_wrapped_agent_is_reported_by_its_own_pid() {
        let lookups = std::cell::Cell::new(0);
        let nested = crate::platform::ForegroundJob {
            process_group_id: 1905,
            processes: vec![
                foreground_process(2460, "python3.13"),
                foreground_process(2124, "node"),
                crate::platform::ForegroundProcess {
                    argv0: Some("claude".into()),
                    ..foreground_process(1905, "2.1.330")
                },
            ],
        };

        let result = wrapped_pane_probe("atuin", Some(nested), &lookups);

        assert_eq!(result.agent, Some(Agent::Claude));
        assert_eq!(result.agent_pid, Some(1905));
    }

    #[test]
    fn a_wrapped_pane_is_not_re_probed_on_every_tick() {
        let lookups = std::cell::Cell::new(0);
        let nested = crate::platform::ForegroundJob {
            process_group_id: 200,
            processes: vec![foreground_process(200, "claude")],
        };

        // What `tcgetpgrp` reports on the pane's own PTY. The nested group
        // never appears there, so reporting it as the probed group would look
        // like a foreground change on the very next tick and re-probe forever.
        let observed = Some(42);
        let result = wrapped_pane_probe("atuin", Some(nested), &lookups);
        let tracked = process_group_for_change_tracking(observed, result.process_group_id);

        assert_eq!(tracked, observed);
        assert!(!foreground_group_changed(observed, tracked));
    }

    #[test]
    fn unrecognized_wrapper_does_not_descend() {
        let lookups = std::cell::Cell::new(0);
        let nested = crate::platform::ForegroundJob {
            process_group_id: 200,
            processes: vec![foreground_process(200, "claude")],
        };

        let result = wrapped_pane_probe("script", Some(nested), &lookups);

        assert_eq!(result.agent, None);
        assert_eq!(lookups.get(), 0);
    }

    #[test]
    fn recognized_wrapper_with_nothing_behind_it_reports_no_agent() {
        let lookups = std::cell::Cell::new(0);

        let result = wrapped_pane_probe("atuin", None, &lookups);

        assert_eq!(result.agent, None);
        assert_eq!(result.process_name, None);
        assert_eq!(result.process_group_id, Some(42));
        assert_eq!(lookups.get(), 1);
    }

    #[test]
    fn recognized_wrapper_hiding_no_agent_reports_no_agent() {
        let lookups = std::cell::Cell::new(0);
        let nested = crate::platform::ForegroundJob {
            process_group_id: 200,
            processes: vec![foreground_process(200, "zsh")],
        };

        let result = wrapped_pane_probe("atuin", Some(nested), &lookups);

        assert_eq!(result.agent, None);
        assert_eq!(lookups.get(), 1);
    }

    #[test]
    fn agent_in_the_pane_own_job_wins_and_skips_the_nested_lookup() {
        let lookups = std::cell::Cell::new(0);
        let nested = crate::platform::ForegroundJob {
            process_group_id: 200,
            processes: vec![foreground_process(200, "codex")],
        };
        let job = crate::platform::ForegroundJob {
            process_group_id: 42,
            processes: vec![
                foreground_process(42, "atuin"),
                foreground_process(43, "claude"),
            ],
        };

        let result = probe_foreground_process_from_jobs(
            42,
            Some(42),
            None,
            || Some(job),
            |_| {
                lookups.set(lookups.get() + 1);
                Some((WRAPPED_SHELL_PID, nested))
            },
            |_| None,
        );

        assert_eq!(result.agent, Some(Agent::Claude));
        assert_eq!(lookups.get(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn wrapped_pane_reports_the_nested_job_as_its_foreground_group() {
        let lookups = std::cell::Cell::new(0);
        let nested = crate::platform::ForegroundJob {
            process_group_id: 200,
            processes: vec![foreground_process(200, "claude")],
        };

        let result = wrapped_pane_probe("atuin", Some(nested), &lookups);

        // The cwd surfaces read this group, so a wrapped pane stops reporting
        // the wrapper's directory.
        assert_eq!(result.nested_process_group_id, Some(200));
        assert_eq!(result.process_name.as_deref(), Some("claude"));
    }

    #[cfg(unix)]
    #[test]
    fn wrapped_pane_at_its_prompt_reports_the_shell_to_watch() {
        let lookups = std::cell::Cell::new(0);
        let nested = crate::platform::ForegroundJob {
            process_group_id: WRAPPED_SHELL_PID,
            processes: vec![foreground_process(WRAPPED_SHELL_PID, "zsh")],
        };

        let result = wrapped_pane_probe("atuin", Some(nested), &lookups);

        assert_eq!(result.agent, None);
        assert_eq!(
            result.wrapped_shell,
            Some(WrappedShell {
                pid: WRAPPED_SHELL_PID,
                foreground_pgid: WRAPPED_SHELL_PID,
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn wrapped_pane_with_an_agent_keeps_watching_the_shell() {
        let lookups = std::cell::Cell::new(0);
        let nested = crate::platform::ForegroundJob {
            process_group_id: 200,
            processes: vec![foreground_process(200, "codex")],
        };

        let result = wrapped_pane_probe("atuin", Some(nested), &lookups);

        assert_eq!(result.agent, Some(Agent::Codex));
        assert_eq!(
            result.wrapped_shell,
            Some(WrappedShell {
                pid: WRAPPED_SHELL_PID,
                foreground_pgid: 200,
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn unwrapped_pane_has_no_shell_to_watch() {
        let lookups = std::cell::Cell::new(0);

        let unrecognized = wrapped_pane_probe("script", None, &lookups);
        let no_nested_pty = wrapped_pane_probe("atuin", None, &lookups);

        assert_eq!(unrecognized.wrapped_shell, None);
        assert_eq!(no_nested_pty.wrapped_shell, None);
    }

    #[cfg(unix)]
    #[test]
    fn wrapped_shell_watch_fires_when_the_hosted_shell_starts_a_command() {
        let mut watch = WrappedShellWatch::default();
        assert!(!watch.poll(|_| panic!("nothing to watch before a probe finds a wrapper")));

        watch.observe(Some(WrappedShell {
            pid: 150,
            foreground_pgid: 150,
        }));
        assert!(!watch.poll(|pid| {
            assert_eq!(pid, 150);
            Some(150)
        }));
        assert!(watch.poll(|_| Some(300)), "a command took the foreground");
        assert!(!watch.poll(|_| Some(300)), "one change fires once");
        assert!(
            watch.poll(|_| Some(150)),
            "back at the prompt is a change too"
        );
    }

    #[cfg(unix)]
    #[test]
    fn wrapped_shell_watch_fires_once_when_the_shell_is_gone() {
        let mut watch = WrappedShellWatch::default();
        watch.observe(Some(WrappedShell {
            pid: 150,
            foreground_pgid: 150,
        }));

        assert!(watch.poll(|_| None));
        assert!(!watch.poll(|_| panic!("a vanished shell is not polled again")));
    }

    #[cfg(unix)]
    #[test]
    fn wrapped_shell_watch_stops_after_a_probe_without_a_wrapper() {
        let mut watch = WrappedShellWatch::default();
        watch.observe(Some(WrappedShell {
            pid: 150,
            foreground_pgid: 150,
        }));
        watch.observe(None);

        assert!(!watch.poll(|_| panic!("an unwrapped pane is not polled")));
    }

    #[cfg(unix)]
    #[test]
    fn pane_without_nested_identification_reports_only_its_own_job() {
        let lookups = std::cell::Cell::new(0);
        let job = crate::platform::ForegroundJob {
            process_group_id: 99,
            processes: vec![foreground_process(99, "codex")],
        };

        let identified = probe_foreground_process_from_jobs(
            42,
            Some(99),
            None,
            || Some(job),
            no_nested_job,
            |_| None,
        );
        let unidentified = wrapped_pane_probe("atuin", None, &lookups);

        assert_eq!(identified.nested_process_group_id, None);
        assert_eq!(identified.process_group_id, Some(99));
        assert_eq!(unidentified.nested_process_group_id, None);
        assert_eq!(unidentified.process_group_id, Some(42));
    }

    #[test]
    fn unwrapped_pane_performs_no_nested_lookup() {
        let lookups = std::cell::Cell::new(0);
        let job = crate::platform::ForegroundJob {
            process_group_id: 99,
            processes: vec![foreground_process(99, "vim")],
        };

        let result = probe_foreground_process_from_jobs(
            42,
            Some(99),
            None,
            || Some(job),
            |_| {
                lookups.set(lookups.get() + 1);
                None
            },
            |_| None,
        );

        assert_eq!(result.agent, None);
        assert_eq!(lookups.get(), 0);
    }

    fn process_probe_input() -> ProcessProbeInput {
        ProcessProbeInput {
            current_agent: None,
            suppressed_agent: None,
            foreground_pgid: Some(42),
            last_foreground_pgid: Some(42),
            has_process_probe: true,
            acquisition_age: None,
            pending_foreground_shell_clear: false,
            pending_restore_probe: false,
            elapsed_since_process_check: std::time::Duration::from_secs(1),
        }
    }

    #[test]
    fn a_settling_managed_start_rechecks_an_identified_agent_fast_and_then_stops() {
        // An identified agent whose process swapped itself in place (a script that execs the real
        // thing keeps its pid and group) is only re-probed every PROCESS_RECHECK_IDENTIFIED, which
        // is longer than an agent start settles. fork issue 183
        let now = std::time::Instant::now();
        let settling = Some(now + std::time::Duration::from_secs(3));
        let identified = ProcessProbeInput {
            current_agent: Some(Agent::Pi),
            elapsed_since_process_check: std::time::Duration::from_millis(600),
            ..process_probe_input()
        };
        let probe = |until, input: ProcessProbeInput| {
            should_probe_foreground_job(ProcessProbeInput {
                acquisition_age: probe_acquisition_age(now, until, input.acquisition_age),
                ..input
            })
        };
        assert!(
            !probe(None, identified),
            "without a managed start the 5 s cadence stands"
        );
        assert!(
            probe(settling, identified),
            "while settling, 600 ms since the last probe is due"
        );
        let fresh = ProcessProbeInput {
            elapsed_since_process_check: std::time::Duration::from_millis(100),
            ..identified
        };
        assert!(
            !probe(settling, fresh),
            "but not more often than the fast recheck"
        );
        let over = Some(now - std::time::Duration::from_millis(1));
        assert!(
            !probe(over, identified),
            "the window is over, back to the normal cadence"
        );
    }

    #[test]
    fn windows_foreground_observation_schedule_preserves_lifecycle_checks() {
        let quiet = ProcessProbeInput {
            current_agent: Some(Agent::Codex),
            ..process_probe_input()
        };
        let before_safety_bound = PROCESS_RECHECK_IDENTIFIED - std::time::Duration::from_millis(1);
        let content_retry = std::time::Duration::from_millis(300);
        let observe = |lifecycle, content_changed, elapsed, input| {
            should_observe_foreground_process_group(lifecycle, content_changed, elapsed, input)
        };
        let content_due = |last: Option<u64>, current, elapsed| {
            last != Some(current) && (last.is_some() || elapsed >= content_retry)
        };

        assert!(!observe(false, false, before_safety_bound, quiet));
        assert!(observe(false, true, before_safety_bound, quiet));
        assert!(observe(true, true, before_safety_bound, quiet));
        assert!(content_due(Some(0), 1, std::time::Duration::ZERO));
        assert!(!content_due(
            None,
            1,
            content_retry - std::time::Duration::from_millis(1)
        ));
        assert!(content_due(None, 1, content_retry));
        assert!(observe(
            false,
            false,
            before_safety_bound,
            ProcessProbeInput {
                elapsed_since_process_check: PROCESS_RECHECK_IDENTIFIED,
                ..quiet
            }
        ));
        assert!(observe(true, false, PROCESS_RECHECK_IDENTIFIED, quiet));

        for immediate in [
            ProcessProbeInput {
                has_process_probe: false,
                ..quiet
            },
            ProcessProbeInput {
                current_agent: None,
                acquisition_age: Some(std::time::Duration::ZERO),
                ..quiet
            },
            ProcessProbeInput {
                pending_restore_probe: true,
                ..quiet
            },
            ProcessProbeInput {
                suppressed_agent: Some(Agent::Codex),
                ..quiet
            },
            ProcessProbeInput {
                pending_foreground_shell_clear: true,
                ..quiet
            },
        ] {
            assert!(observe(false, false, std::time::Duration::ZERO, immediate));
        }
    }

    #[test]
    fn unchanged_unidentified_foreground_group_skips_full_process_probe() {
        assert!(!should_probe_foreground_job(process_probe_input()));
    }

    #[test]
    fn unidentified_foreground_group_change_runs_full_process_probe() {
        assert!(should_probe_foreground_job(ProcessProbeInput {
            foreground_pgid: Some(43),
            ..process_probe_input()
        }));
    }

    #[test]
    fn unidentified_pane_gets_initial_process_probe() {
        assert!(should_probe_foreground_job(ProcessProbeInput {
            has_process_probe: false,
            ..process_probe_input()
        }));
    }

    #[test]
    fn stable_unidentified_foreground_group_has_no_safety_process_probe() {
        assert!(!should_probe_foreground_job(ProcessProbeInput {
            elapsed_since_process_check: PROCESS_RECHECK_MISSING_FOREGROUND_GROUP,
            ..process_probe_input()
        }));
    }

    #[test]
    fn unidentified_pane_without_foreground_group_uses_safety_process_probe() {
        assert!(!should_probe_foreground_job(ProcessProbeInput {
            foreground_pgid: None,
            last_foreground_pgid: None,
            ..process_probe_input()
        }));
        assert!(should_probe_foreground_job(ProcessProbeInput {
            foreground_pgid: None,
            last_foreground_pgid: None,
            elapsed_since_process_check: PROCESS_RECHECK_MISSING_FOREGROUND_GROUP,
            ..process_probe_input()
        }));
    }

    #[test]
    fn unidentified_pane_probes_when_foreground_group_disappears() {
        assert!(should_probe_foreground_job(ProcessProbeInput {
            foreground_pgid: None,
            last_foreground_pgid: Some(42),
            ..process_probe_input()
        }));
    }

    #[test]
    fn inferred_group_does_not_trigger_a_probe_on_every_tick() {
        let tracked = process_group_for_change_tracking(None, Some(300));
        assert_eq!(tracked, None);
        assert!(!should_probe_foreground_job(ProcessProbeInput {
            current_agent: Some(Agent::Claude),
            foreground_pgid: None,
            last_foreground_pgid: tracked,
            elapsed_since_process_check: std::time::Duration::from_millis(300),
            ..process_probe_input()
        }));
    }

    #[test]
    fn pending_shell_clear_and_restore_force_process_probes() {
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: Some(Agent::Codex),
            pending_foreground_shell_clear: true,
            ..process_probe_input()
        }));
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: Some(Agent::Codex),
            pending_restore_probe: true,
            ..process_probe_input()
        }));
    }

    #[test]
    fn lifecycle_authority_skips_stable_routine_process_probe() {
        assert!(should_skip_process_probe_for_lifecycle_authority(
            true,
            ProcessProbeInput {
                current_agent: Some(Agent::Pi),
                elapsed_since_process_check: PROCESS_RECHECK_IDENTIFIED,
                ..process_probe_input()
            }
        ));
        assert!(!should_skip_process_probe_for_lifecycle_authority(
            false,
            ProcessProbeInput {
                current_agent: Some(Agent::Pi),
                elapsed_since_process_check: PROCESS_RECHECK_IDENTIFIED,
                ..process_probe_input()
            }
        ));
    }

    #[test]
    fn lifecycle_authority_keeps_periodic_probes_without_an_observed_group() {
        let input = ProcessProbeInput {
            current_agent: Some(Agent::Pi),
            foreground_pgid: None,
            last_foreground_pgid: None,
            elapsed_since_process_check: PROCESS_RECHECK_IDENTIFIED,
            ..process_probe_input()
        };
        assert!(!should_skip_process_probe_for_lifecycle_authority(
            true, input
        ));
        assert!(should_probe_foreground_job(input));
    }

    #[test]
    fn lifecycle_authority_preserves_process_exit_and_release_probes() {
        assert!(!should_skip_process_probe_for_lifecycle_authority(
            true,
            ProcessProbeInput {
                current_agent: Some(Agent::Pi),
                pending_foreground_shell_clear: true,
                ..process_probe_input()
            }
        ));
        assert!(!should_skip_process_probe_for_lifecycle_authority(
            true,
            ProcessProbeInput {
                current_agent: Some(Agent::Pi),
                suppressed_agent: Some(Agent::Pi),
                ..process_probe_input()
            }
        ));
    }

    #[test]
    fn lifecycle_authority_preserves_initial_and_foreground_group_change_probes() {
        assert!(!should_skip_process_probe_for_lifecycle_authority(
            true,
            ProcessProbeInput {
                current_agent: None,
                has_process_probe: false,
                ..process_probe_input()
            }
        ));
        assert!(!should_skip_process_probe_for_lifecycle_authority(
            true,
            ProcessProbeInput {
                current_agent: Some(Agent::Pi),
                foreground_pgid: Some(43),
                ..process_probe_input()
            }
        ));
    }

    #[test]
    fn pending_release_forces_initial_process_probe() {
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: Some(Agent::Codex),
            suppressed_agent: Some(Agent::Codex),
            has_process_probe: false,
            ..process_probe_input()
        }));
    }

    #[test]
    fn pending_release_forces_process_probe_after_runtime_identity_clears() {
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: None,
            suppressed_agent: Some(Agent::Codex),
            has_process_probe: false,
            ..process_probe_input()
        }));
    }

    #[test]
    fn pending_release_skips_repeated_probe_when_foreground_group_is_stable() {
        assert!(!should_probe_foreground_job(ProcessProbeInput {
            current_agent: None,
            suppressed_agent: Some(Agent::Codex),
            ..process_probe_input()
        }));
    }

    #[test]
    fn pending_release_probes_when_foreground_group_changes() {
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: None,
            suppressed_agent: Some(Agent::Codex),
            foreground_pgid: Some(43),
            ..process_probe_input()
        }));
    }

    #[test]
    fn acquisition_window_catches_delayed_same_group_wrapper_startup() {
        assert!(!should_probe_foreground_job(ProcessProbeInput {
            current_agent: None,
            acquisition_age: Some(std::time::Duration::from_millis(1250)),
            elapsed_since_process_check: PROCESS_ACQUISITION_FAST_RECHECK
                - std::time::Duration::from_millis(1),
            ..process_probe_input()
        }));
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: None,
            acquisition_age: Some(std::time::Duration::from_millis(1250)),
            elapsed_since_process_check: PROCESS_ACQUISITION_FAST_RECHECK,
            ..process_probe_input()
        }));
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: None,
            acquisition_age: Some(std::time::Duration::from_secs(5)),
            elapsed_since_process_check: PROCESS_ACQUISITION_SLOW_RECHECK,
            ..process_probe_input()
        }));
        assert!(!should_probe_foreground_job(ProcessProbeInput {
            current_agent: None,
            acquisition_age: Some(PROCESS_ACQUISITION_WINDOW + std::time::Duration::from_millis(1),),
            elapsed_since_process_check: PROCESS_ACQUISITION_SLOW_RECHECK,
            ..process_probe_input()
        }));
    }

    #[test]
    fn content_change_starts_bounded_unidentified_acquisition_window() {
        let now = std::time::Instant::now();
        let mut acquisition_started_at = None;
        let mut last_content_change_at = None;

        sync_content_change_acquisition(
            None,
            None,
            false,
            true,
            now,
            &mut acquisition_started_at,
            &mut last_content_change_at,
        );
        assert_eq!(acquisition_started_at, Some(now));
        assert_eq!(last_content_change_at, Some(now));

        let later = now + std::time::Duration::from_secs(1);
        sync_content_change_acquisition(
            None,
            None,
            false,
            true,
            later,
            &mut acquisition_started_at,
            &mut last_content_change_at,
        );
        assert_eq!(
            acquisition_started_at,
            Some(now),
            "changed frames should not refresh the acquisition window"
        );
        assert_eq!(last_content_change_at, Some(later));

        let quiet_after_window =
            later + PROCESS_ACQUISITION_WINDOW + PROCESS_ACQUISITION_IDLE_RESET;
        sync_content_change_acquisition(
            None,
            None,
            false,
            false,
            quiet_after_window,
            &mut acquisition_started_at,
            &mut last_content_change_at,
        );
        assert_eq!(acquisition_started_at, None);
        assert_eq!(last_content_change_at, None);

        let next_burst = quiet_after_window + std::time::Duration::from_secs(1);
        sync_content_change_acquisition(
            None,
            None,
            false,
            true,
            next_burst,
            &mut acquisition_started_at,
            &mut last_content_change_at,
        );
        assert_eq!(acquisition_started_at, Some(next_burst));
        assert_eq!(last_content_change_at, Some(next_burst));
    }

    #[test]
    fn content_change_does_not_start_acquisition_when_process_probe_has_other_signal() {
        let now = std::time::Instant::now();
        let mut acquisition_started_at = None;
        let mut last_content_change_at = None;

        sync_content_change_acquisition(
            Some(Agent::Codex),
            None,
            false,
            true,
            now,
            &mut acquisition_started_at,
            &mut last_content_change_at,
        );
        assert_eq!(acquisition_started_at, None);
        assert_eq!(last_content_change_at, None);

        sync_content_change_acquisition(
            None,
            Some(Agent::Codex),
            false,
            true,
            now,
            &mut acquisition_started_at,
            &mut last_content_change_at,
        );
        assert_eq!(acquisition_started_at, None);
        assert_eq!(last_content_change_at, None);

        sync_content_change_acquisition(
            None,
            None,
            true,
            true,
            now,
            &mut acquisition_started_at,
            &mut last_content_change_at,
        );
        assert_eq!(acquisition_started_at, None);
        assert_eq!(last_content_change_at, None);
    }

    #[test]
    fn content_change_restarts_stale_process_group_acquisition_window() {
        let now = std::time::Instant::now();
        let stale_start = now - PROCESS_ACQUISITION_WINDOW - std::time::Duration::from_millis(1);
        let mut acquisition_started_at = Some(stale_start);
        let mut last_content_change_at = None;

        sync_content_change_acquisition(
            None,
            None,
            false,
            true,
            now,
            &mut acquisition_started_at,
            &mut last_content_change_at,
        );

        assert_eq!(acquisition_started_at, Some(now));
        assert_eq!(last_content_change_at, Some(now));
    }

    #[test]
    fn release_expiry_can_force_reacquire_probe_by_resetting_probe_state() {
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: None,
            has_process_probe: false,
            ..process_probe_input()
        }));
    }

    #[test]
    fn identified_agent_uses_shorter_safety_process_probe() {
        assert!(!should_probe_foreground_job(ProcessProbeInput {
            current_agent: Some(Agent::Codex),
            elapsed_since_process_check: PROCESS_RECHECK_IDENTIFIED
                - std::time::Duration::from_millis(1),
            ..process_probe_input()
        }));
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: Some(Agent::Codex),
            elapsed_since_process_check: PROCESS_RECHECK_IDENTIFIED,
            ..process_probe_input()
        }));
    }

    #[test]
    fn identified_agent_probes_when_foreground_group_disappears() {
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: Some(Agent::Codex),
            foreground_pgid: None,
            last_foreground_pgid: Some(42),
            elapsed_since_process_check: PROCESS_RECHECK_IDENTIFIED
                - std::time::Duration::from_millis(1),
            ..process_probe_input()
        }));
    }

    #[test]
    fn stable_missing_foreground_group_uses_safety_process_probe() {
        assert!(!should_probe_foreground_job(ProcessProbeInput {
            current_agent: Some(Agent::Codex),
            foreground_pgid: None,
            last_foreground_pgid: None,
            elapsed_since_process_check: PROCESS_RECHECK_IDENTIFIED
                - std::time::Duration::from_millis(1),
            ..process_probe_input()
        }));
        assert!(should_probe_foreground_job(ProcessProbeInput {
            current_agent: Some(Agent::Codex),
            foreground_pgid: None,
            last_foreground_pgid: None,
            elapsed_since_process_check: PROCESS_RECHECK_IDENTIFIED,
            ..process_probe_input()
        }));
    }

    #[test]
    fn transient_process_miss_keeps_current_agent_detected() {
        let mut presence = AgentDetectionPresence::from_agent(Some(Agent::Pi));

        let changed = presence.observe_process_probe(None);

        assert!(!changed, "one miss should not clear the detected agent");
        assert_eq!(presence.current_agent(), Some(Agent::Pi));
    }

    #[test]
    fn agent_only_clears_after_confirmation_misses() {
        let mut presence = AgentDetectionPresence::from_agent(Some(Agent::Pi));

        for attempt in 1..AGENT_MISS_CONFIRMATION_ATTEMPTS {
            let changed = presence.observe_process_probe(None);
            assert!(
                !changed,
                "miss {attempt} should stay in the confirmation window"
            );
            assert_eq!(presence.current_agent(), Some(Agent::Pi));
        }

        let changed = presence.observe_process_probe(None);
        assert!(changed, "last confirmation miss should clear the agent");
        assert_eq!(presence.current_agent(), None);
    }

    #[tokio::test]
    async fn hook_authority_notifies_only_on_activation_transitions() {
        let runtime = PaneRuntime::test_with_screen_bytes(80, 24, b"");
        let reset_notify = runtime.agent_detection_reset_notify_for_test();

        runtime.set_detection_authority(DetectionAuthority::Hook);
        tokio::time::timeout(
            std::time::Duration::from_millis(50),
            reset_notify.notified(),
        )
        .await
        .expect("entering hook authority should notify detection reset");

        runtime.set_detection_authority(DetectionAuthority::Hook);
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(20),
                reset_notify.notified()
            )
            .await
            .is_err(),
            "repeated true-to-true sync should not notify detection reset"
        );

        runtime.set_detection_authority(DetectionAuthority::Process);
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(20),
                reset_notify.notified()
            )
            .await
            .is_err(),
            "true-to-false transition should not notify detection reset"
        );

        runtime.set_detection_authority(DetectionAuthority::Hook);
        tokio::time::timeout(
            std::time::Duration::from_millis(50),
            reset_notify.notified(),
        )
        .await
        .expect("re-entering hook authority should notify detection reset");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spawned_pane_process_sees_fish_handle_reflow() {
        let output_dir = std::env::temp_dir().join(format!(
            "herdr-fish-handle-reflow-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&output_dir).unwrap();
        let output_path = output_dir.join("out.txt");
        let (events, _event_rx) = mpsc::channel(8);
        // The cwd keeps the temp path out of the shell command line.
        let runtime = PaneRuntime::spawn_shell_command(
            PaneId::from_raw(42),
            24,
            80,
            output_dir.clone(),
            "printf '%s\\n' \"$fish_handle_reflow\" > out.txt",
            &PaneLaunchEnv::default(),
            AgentDetection::Disabled,
            RuntimeChoice::Preferred,
            0,
            crate::terminal_theme::TerminalTheme::default(),
            None,
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        )
        .unwrap();

        let output = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Ok(output) = std::fs::read_to_string(&output_path) {
                    if output.ends_with('\n') {
                        break output;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("pane process should write its env");
        runtime.shutdown();
        let _ = std::fs::remove_dir_all(&output_dir);

        let expected = std::env::var(FISH_HANDLE_REFLOW_ENV_VAR).unwrap_or_else(|_| "0".into());
        assert_eq!(output, format!("{expected}\n"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spawned_pty_reader_aggregates_terminal_bells() {
        let (events, mut event_rx) = mpsc::channel(8);
        let pane_id = PaneId::from_raw(42);
        let runtime = PaneRuntime::spawn_shell_command(
            pane_id,
            24,
            80,
            std::env::temp_dir(),
            "printf '\\a\\a'; sleep 0.05",
            &PaneLaunchEnv::default(),
            AgentDetection::Disabled,
            RuntimeChoice::Preferred,
            0,
            crate::terminal_theme::TerminalTheme::default(),
            None,
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        )
        .unwrap();

        let bell = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Some(AppEvent::TerminalBell {
                    pane_id: delivered_pane,
                    count,
                }) = event_rx.recv().await
                {
                    break (delivered_pane, count);
                }
            }
        })
        .await
        .expect("PTY reader should publish terminal bells");

        assert_eq!(bell, (pane_id, 2));
        runtime.shutdown();
    }

    #[tokio::test]
    async fn state_changed_event_waits_for_queue_space_instead_of_dropping() {
        let (tx, mut rx) = mpsc::channel(1);
        let pane_id = PaneId::from_raw(42);

        tx.try_send(AppEvent::UpdateReady {
            version: "9.9.9".into(),
            install_command: "herdr update".into(),
        })
        .unwrap();

        let publish = publish_state_changed_event(
            tx.clone(),
            pane_id,
            Some(Agent::Pi),
            AgentState::Idle,
            false,
            false,
            false,
            None,
            false,
            std::time::Instant::now(),
        );
        tokio::pin!(publish);

        let blocked = tokio::time::timeout(std::time::Duration::from_millis(20), async {
            (&mut publish).await;
        })
        .await;
        assert!(
            blocked.is_err(),
            "publisher should wait for queue space instead of dropping StateChanged"
        );

        let first = tokio::time::timeout(std::time::Duration::from_millis(50), rx.recv())
            .await
            .expect("queue should yield first event")
            .expect("sender still alive");
        assert!(matches!(first, AppEvent::UpdateReady { .. }));

        tokio::time::timeout(std::time::Duration::from_millis(50), async {
            (&mut publish).await;
        })
        .await
        .expect("publisher should complete once queue space is available");

        let second = tokio::time::timeout(std::time::Duration::from_millis(50), rx.recv())
            .await
            .expect("queue should yield second event")
            .expect("sender still alive");
        assert!(matches!(
            second,
            AppEvent::StateChanged {
                pane_id: delivered_pane,
                agent: Some(Agent::Pi),
                state: AgentState::Idle,
                visible_blocker: false,
                visible_working: false,
                background_work: false,
                blocked_reason: None,
                process_exited: false,
                observed_at: _,
            } if delivered_pane == pane_id
        ));
    }

    #[tokio::test]
    async fn codex_prompt_observation_revokes_on_working_or_skipped_screen() {
        let (tx, mut rx) = mpsc::channel(4);
        let pane_id = PaneId::from_raw(42);
        let detection = crate::detect::AgentDetection {
            state: AgentState::Unknown,
            skip_state_update: false,
            visible_idle: false,
            visible_blocker: false,
            visible_working: false,
            background_work: false,
            blocked_reason: None,
        };
        let mut last_ready = false;
        let prompt = "› Ask Codex to do anything";
        publish_codex_prompt_observation(
            &tx,
            pane_id,
            Some(Agent::Codex),
            prompt,
            Some(&detection),
            false,
            &mut last_ready,
        )
        .await;
        assert!(matches!(
            rx.recv().await,
            Some(AppEvent::CodexPromptObserved { ready: true, .. })
        ));
        publish_codex_prompt_observation(
            &tx,
            pane_id,
            Some(Agent::Codex),
            prompt,
            Some(&detection),
            false,
            &mut last_ready,
        )
        .await;
        assert!(rx.try_recv().is_err());
        let working = crate::detect::AgentDetection {
            state: AgentState::Working,
            ..detection
        };
        publish_codex_prompt_observation(
            &tx,
            pane_id,
            Some(Agent::Codex),
            prompt,
            Some(&working),
            false,
            &mut last_ready,
        )
        .await;
        assert!(matches!(
            rx.recv().await,
            Some(AppEvent::CodexPromptObserved { ready: false, .. })
        ));
        publish_codex_prompt_observation(
            &tx,
            pane_id,
            Some(Agent::Codex),
            prompt,
            Some(&detection),
            false,
            &mut last_ready,
        )
        .await;
        assert!(matches!(
            rx.recv().await,
            Some(AppEvent::CodexPromptObserved { ready: true, .. })
        ));
        publish_codex_prompt_observation(
            &tx,
            pane_id,
            Some(Agent::Codex),
            prompt,
            None,
            false,
            &mut last_ready,
        )
        .await;
        assert!(matches!(
            rx.recv().await,
            Some(AppEvent::CodexPromptObserved { ready: false, .. })
        ));
        publish_codex_prompt_observation(
            &tx,
            pane_id,
            Some(Agent::Codex),
            prompt,
            Some(&detection),
            false,
            &mut last_ready,
        )
        .await;
        assert!(matches!(
            rx.recv().await,
            Some(AppEvent::CodexPromptObserved { ready: true, .. })
        ));
    }

    /// Regression: a title carried across a live handoff must be registered as
    /// a pending title source on import. `seed_terminal_title` only writes the
    /// runtime's own fields, and the app-level `TerminalState.terminal_title`
    /// the sidebar reads is refreshed solely from
    /// `render_dirty.pending_terminal_title_sources()`. Without the
    /// registration a seeded title is invisible until the child re-emits
    /// OSC 0/2, so every idle agent's sidebar row goes blank after an upgrade.
    #[cfg(unix)]
    #[tokio::test]
    async fn importing_a_handoff_pane_registers_its_seeded_title_for_sync() {
        fn import(title: Option<&str>) -> (Arc<RenderSignal>, PaneId) {
            let pair = native_pty_system()
                .openpty(PtySize {
                    rows: 24,
                    cols: 80,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .expect("openpty");
            let owned = runtime_io::test_dup_master_fd(&pair);
            let pane_id = PaneId::alloc();
            let state = crate::handoff_runtime::HandoffRuntimeState {
                pane_id: pane_id.raw(),
                child_pid: std::process::id(),
                rows: 24,
                cols: 80,
                cell_width_px: 10,
                cell_height_px: 20,
                keyboard_protocol_flags: 0,
                keyboard_protocol_ansi: None,
                input_state: None,
                terminal_title: title.map(str::to_string),
                initial_history_ansi: None,
                agent: None,
                agent_state: None,
                hook_agent_state: None,
                unseen: false,
                pane_job: None,
                program_status: None,
            };
            let render_dirty = Arc::new(RenderSignal::new());
            let (events, _event_rx) = mpsc::channel(8);
            let runtime = PaneRuntime::from_handoff_fd(
                crate::handoff_runtime::ImportedHandoffRuntime {
                    master_fd: owned,
                    state,
                },
                1024 * 1024,
                crate::terminal_theme::TerminalTheme::default(),
                None,
                events,
                Arc::new(Notify::new()),
                Arc::clone(&render_dirty),
            )
            .expect("import handoff pane");
            std::mem::forget(runtime);
            drop(pair);
            (render_dirty, pane_id)
        }

        let (with_title, pane_id) = import(Some("\u{2733} infra-relay"));
        assert!(
            with_title
                .pending_terminal_title_sources()
                .contains(&pane_id),
            "a seeded title must register its pane so the first sync lifts it \
             into app-level terminal state"
        );

        let (without_title, pane_id) = import(None);
        assert!(
            !without_title
                .pending_terminal_title_sources()
                .contains(&pane_id),
            "an import with no title must not queue pointless title work"
        );
    }

    fn test_foreground_job(process_group_id: u32, pids: &[u32]) -> crate::platform::ForegroundJob {
        crate::platform::ForegroundJob {
            process_group_id,
            processes: pids
                .iter()
                .map(|pid| crate::platform::ForegroundProcess {
                    pid: *pid,
                    name: format!("p{pid}"),
                    argv0: None,
                    argv: None,
                    cmdline: None,
                })
                .collect(),
        }
    }

    fn test_cwd(pid: u32) -> Option<std::path::PathBuf> {
        Some(std::path::PathBuf::from(format!("/p{pid}")))
    }

    #[test]
    fn foreground_job_cwd_falls_back_to_a_member_when_the_leader_cannot_answer() {
        let job = test_foreground_job(20, &[10, 20]);

        let cwd = foreground_job_cwd(&job, |pid| {
            (pid != 20).then(|| std::path::PathBuf::from(format!("/p{pid}")))
        });

        assert_eq!(cwd, Some(std::path::PathBuf::from("/p10")));
    }

    #[test]
    fn foreground_job_cwd_is_none_when_nothing_can_answer() {
        let job = test_foreground_job(20, &[10, 20]);

        assert_eq!(foreground_job_cwd(&job, |_| None), None);
    }

    #[test]
    fn foreground_job_cwd_prefers_the_leader_over_an_earlier_member() {
        let job = test_foreground_job(20, &[10, 20]);

        let cwd = foreground_job_cwd(&job, |pid| {
            Some(std::path::PathBuf::from(format!("/p{pid}")))
        });

        assert_eq!(cwd, Some(std::path::PathBuf::from("/p20")));
    }

    #[test]
    fn pane_launch_env_removes_stale_pty_proxy_vars() {
        let mut cmd = CommandBuilder::new("shell");
        cmd.env("ATUIN_PTY_PROXY_ACTIVE", "1");
        cmd.env("ATUIN_PTY_PROXY_TMUX", "");
        cmd.env("ATUIN_SESSION", "019ffa9d6d347ca1bbe547421eef391f");

        apply_pane_launch_env(&mut cmd, &PaneLaunchEnv::default());

        for var in STALE_PTY_PROXY_ENV_VARS {
            assert!(cmd.get_env(var).is_none(), "{var} should not reach panes");
        }
        assert_eq!(
            cmd.get_env("ATUIN_SESSION"),
            Some(std::ffi::OsStr::new("019ffa9d6d347ca1bbe547421eef391f")),
            "only the proxy's own re-entry marks are stale, not the rest of atuin"
        );
    }

    #[test]
    fn pane_launch_env_removes_stale_ssh_connection_vars() {
        fn launch() -> CommandBuilder {
            let mut cmd = CommandBuilder::new("shell");
            cmd.env("SSH_CLIENT", "192.0.2.1 51234 22");
            cmd.env("SSH_CONNECTION", "192.0.2.1 51234 192.0.2.2 22");
            cmd.env("SSH_TTY", "/dev/pts/0");
            cmd.env("SSH_AUTH_SOCK", "/tmp/agent.sock");
            apply_pane_launch_env(&mut cmd, &PaneLaunchEnv::default());
            cmd
        }
        fn assert_connection_vars_removed(cmd: &CommandBuilder) {
            for var in STALE_SSH_CONNECTION_ENV_VARS {
                assert!(cmd.get_env(var).is_none(), "{var} should not reach panes");
            }
        }

        // Forwarding goes through herdr's stable agent link when the session
        // has one, and otherwise keeps the inherited socket. The test builds
        // that session itself, so it does not depend on a herdr running on the
        // machine that runs the tests.
        #[cfg(unix)]
        let host = crate::config::IsolatedHostEnv::new("pane-ssh-agent");
        #[cfg(unix)]
        let link = {
            let link = crate::platform::ssh_agent::socket_path();
            assert_eq!(link, host.dir().join("herdr.sock.agent"));
            link
        };

        // No link in the session: the inherited agent socket stays.
        let cmd = launch();
        assert_connection_vars_removed(&cmd);
        assert_eq!(
            cmd.get_env("SSH_AUTH_SOCK"),
            Some(OsStr::new("/tmp/agent.sock")),
            "without a stable link, agent forwarding keeps the inherited socket"
        );

        // A link in the session: panes get it instead of the inherited socket.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/tmp/agent.sock", &link).unwrap();
            let cmd = launch();
            assert_connection_vars_removed(&cmd);
            assert_eq!(
                cmd.get_env("SSH_AUTH_SOCK"),
                Some(link.as_os_str()),
                "with a stable link, panes forward through it"
            );
        }
    }

    #[test]
    fn resolved_cwd_refresh_holds_off_until_the_interval_elapses() {
        let cell = Arc::new(Mutex::new(None));
        let mut last = None;
        let start = std::time::Instant::now();

        refresh_resolved_cwd(
            || Some(std::path::PathBuf::from("/first")),
            &cell,
            &mut last,
            start,
        );
        assert_eq!(
            cell.lock().unwrap().clone(),
            Some(std::path::PathBuf::from("/first"))
        );

        refresh_resolved_cwd(
            || panic!("a second refresh inside the interval must not resolve"),
            &cell,
            &mut last,
            start + RESOLVED_CWD_REFRESH_INTERVAL / 2,
        );

        refresh_resolved_cwd(
            || Some(std::path::PathBuf::from("/second")),
            &cell,
            &mut last,
            start + RESOLVED_CWD_REFRESH_INTERVAL,
        );
        assert_eq!(
            cell.lock().unwrap().clone(),
            Some(std::path::PathBuf::from("/second")),
            "the refresh runs on its own clock, not on a foreground group change"
        );
    }

    #[test]
    fn resolved_cwd_refresh_keeps_the_last_directory_when_resolution_fails() {
        let cell = Arc::new(Mutex::new(Some(std::path::PathBuf::from("/known"))));
        let mut last = None;

        refresh_resolved_cwd(|| None, &cell, &mut last, std::time::Instant::now());

        assert_eq!(
            cell.lock().unwrap().clone(),
            Some(std::path::PathBuf::from("/known")),
            "a failed resolution must not blank a pane that has a known directory"
        );
    }

    #[test]
    fn resolved_pane_cwd_falls_back_to_the_child_when_the_nested_job_cannot_answer() {
        let cwd = resolved_pane_cwd(
            7,
            |_| Some(test_foreground_job(20, &[20])),
            |pid| (pid == 7).then(|| std::path::PathBuf::from("/p7")),
        );

        assert_eq!(cwd, Some(std::path::PathBuf::from("/p7")));
    }

    #[test]
    fn resolved_pane_cwd_is_none_when_nothing_can_answer() {
        assert_eq!(resolved_pane_cwd(7, |_| None, |_| None), None);
    }

    #[test]
    fn resolved_pane_cwd_is_none_without_a_child_process() {
        let cwd = resolved_pane_cwd(
            0,
            |_| panic!("a pane with no child must not be probed"),
            test_cwd,
        );

        assert_eq!(cwd, None);
    }

    #[test]
    fn resolved_pane_cwd_prefers_the_shell_below_a_nested_pty() {
        let cwd = resolved_pane_cwd(7, |_| Some(test_foreground_job(20, &[20])), test_cwd);

        assert_eq!(
            cwd,
            Some(std::path::PathBuf::from("/p20")),
            "a wrapper's own directory must not outrank the shell it re-runs"
        );
    }

    // Fork issue 304: behind atuin the pane reported the directory of a language
    // server claude had started, and the space lost its branch line.
    fn wrapped_claude_job() -> crate::platform::ForegroundJob {
        crate::platform::ForegroundJob {
            process_group_id: 1905,
            processes: vec![
                foreground_process(2460, "python3.13"),
                foreground_process(2124, "node"),
                foreground_process(2301, "pyright-langserver"),
                crate::platform::ForegroundProcess {
                    argv0: Some("claude".into()),
                    ..foreground_process(1905, "2.1.330")
                },
            ],
        }
    }

    #[test]
    fn resolved_pane_cwd_of_a_wrapped_agent_is_the_agent_s_own() {
        let cwd = resolved_pane_cwd(
            7,
            |_| Some(wrapped_claude_job()),
            |pid| {
                Some(std::path::PathBuf::from(match pid {
                    1905 => "/repo",
                    7 => "/atuin-launch",
                    _ => "/pyright/dist",
                }))
            },
        );

        assert_eq!(cwd, Some(std::path::PathBuf::from("/repo")));
    }

    #[test]
    fn resolved_pane_cwd_never_falls_to_a_helper_of_a_wrapped_agent() {
        let cwd = resolved_pane_cwd(
            7,
            |_| Some(wrapped_claude_job()),
            |pid| (pid != 1905).then(|| std::path::PathBuf::from(format!("/p{pid}"))),
        );

        assert_eq!(
            cwd, None,
            "a helper's or the wrapper's directory must not stand in for the agent's"
        );
    }

    #[test]
    fn resolved_pane_cwd_uses_the_direct_child_without_a_nested_pty() {
        let cwd = resolved_pane_cwd(7, |_| None, test_cwd);

        assert_eq!(cwd, Some(std::path::PathBuf::from("/p7")));
    }
}
