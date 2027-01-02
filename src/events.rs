//! Internal app events delivered via channel.
//!
//! Background tasks (PTY child watchers, future hook listeners, etc.) send
//! events to the main loop through this channel. No polling needed.

use std::time::Instant;

use crate::detect::{Agent, AgentState, ProgramStatus};
use crate::layout::PaneId;
use crate::workspace::{GitStatusCacheEntry, WorkspaceGitStatus};

#[derive(Debug)]
pub struct ApiWorktreeAddRequest {
    pub id: String,
    pub operation_id: u64,
    pub checkout_key: std::path::PathBuf,
    pub source_workspace_id: Option<String>,
    pub source_existing_membership: Option<crate::workspace::WorktreeSpaceMembership>,
    pub source_checkout_path: std::path::PathBuf,
    pub source_repo_root: std::path::PathBuf,
    pub repo_key: String,
    pub repo_name: String,
    pub label: Option<String>,
    pub focus: bool,
    pub respond_to: std::sync::mpsc::Sender<String>,
}

#[derive(Debug)]
pub struct WorktreeAddResult {
    pub path: std::path::PathBuf,
    pub api_request: Option<ApiWorktreeAddRequest>,
    pub result: Result<(), String>,
}

#[derive(Debug)]
pub struct ApiWorktreeRemoveRequest {
    pub id: String,
    pub operation_id: u64,
    pub checkout_key: std::path::PathBuf,
    pub shutdown_panes: Vec<crate::layout::PaneId>,
    pub respond_to: std::sync::mpsc::Sender<String>,
}

#[derive(Debug)]
pub struct WorktreeRemoveResult {
    pub workspace_id: String,
    pub path: std::path::PathBuf,
    pub workspace: Option<Box<crate::api::schema::WorkspaceInfo>>,
    pub worktree: Option<Box<crate::api::schema::WorktreeInfo>>,
    pub forced: bool,
    pub api_request: Option<ApiWorktreeRemoveRequest>,
    pub result: Result<(), String>,
}

#[derive(Debug)]
pub struct WorktreeReadResult {
    // Keep the slot until completion is consumed, including time queued on the app loop.
    pub(crate) _permit: tokio::sync::OwnedSemaphorePermit,
    pub(crate) client_local: bool,
    pub(crate) request: crate::api::schema::Request,
    pub(crate) source_workspace_id: Option<String>,
    pub(crate) source_cwd: Option<std::path::PathBuf>,
    pub(crate) result: Result<WorktreeReadData, (String, String)>,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

/// A `pane.orphan.adopt` request whose worker found its orphan (fork issue
/// 347): `found` is the link a new pane attaches with and the orphan's
/// folder, or why it is not adopted.
#[cfg(unix)]
#[derive(Debug)]
pub struct CoreOrphanFound {
    pub(crate) id: String,
    pub(crate) workspace_id: Option<String>,
    pub(crate) orphan: crate::pane::UnclaimedCoreTerminal,
    pub(crate) found: Result<(crate::pane::CoreTerminalLink, Option<std::path::PathBuf>), String>,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

#[derive(Debug)]
pub(crate) struct WorktreeReadData {
    pub source_checkout_path: std::path::PathBuf,
    pub source_repo_root: std::path::PathBuf,
    pub repo_key: String,
    pub repo_name: String,
    pub entries: Vec<crate::worktree::ExistingWorktree>,
}

/// What the resume worker did for one suspended pane (core-phase3 D2).
pub enum ResumeOutcome {
    Started(Box<crate::terminal::TerminalRuntime>),
    /// The program could not start.
    Failed(String),
    /// The core it needs did not answer: the pane stays suspended.
    CoreNotReady,
}

impl std::fmt::Debug for ResumeOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Started(_) => f.write_str("Started"),
            Self::Failed(err) => f.debug_tuple("Failed").field(err).finish(),
            Self::CoreNotReady => f.write_str("CoreNotReady"),
        }
    }
}

/// Why a core that saved panes wait for was not brought up (fork issue 639).
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreNotStarted {
    /// The one start failed, with its reason.
    Failed(String),
    /// This server was started over SSH: a core it starts would run outside
    /// the desktop session.
    OverSsh,
}

#[cfg(unix)]
impl CoreNotStarted {
    /// The notice for the core of `session`, the command first.
    pub(crate) fn notice(&self, session: &str) -> String {
        // `default` is the session `hc` takes when none is named.
        let command = if session == "default" {
            "hc server start".to_string()
        } else {
            format!("HC_SESSION={session} hc server start")
        };
        match self {
            Self::Failed(reason) => format!(
                "Run `{command}`. Saved panes wait for Herdr Core (session {session}) and attach once it runs. Herdr could not start it: {reason}"
            ),
            Self::OverSsh => format!(
                "Run `{command}` in a terminal on the computer itself, not over SSH. Saved panes wait for Herdr Core (session {session}) and attach once it runs. This Herdr server was started over SSH, so it does not start the core."
            ),
        }
    }
}

/// An event from a background task to the main loop.
#[derive(Debug)]
pub enum AppEvent {
    /// The task store thread reported (fork issue 241).
    TaskStore {
        /// Which task service sent it; events of one that was replaced are
        /// dropped.
        generation: u64,
        event: crate::tasks::StoreEvent,
    },
    /// A run of a task crossed its five minutes: its shown status changed with
    /// the clock alone (fork issue 241).
    TaskStatusDue {
        /// Which task service the timer was armed for.
        generation: u64,
    },
    /// A pane's child process exited.
    PaneDied {
        pane_id: PaneId,
        exit_reason: crate::platform::ChildExitReason,
    },
    /// herdr-core did not confirm that a closed pane's program ended.
    CoreProgramUnended(crate::pane::UnendedCoreProgram),
    /// The old program of a respawned agent's pane ended.
    AgentCanStart {
        terminal_id: crate::terminal::TerminalId,
    },
    /// A worktree-removal runtime could not be restored normally.
    WorktreeRuntimeRestoreFailed { pane_id: PaneId, operation_id: u64 },
    /// Process detection identified an agent before its screen state was confirmed.
    AgentProcessDetected {
        pane_id: PaneId,
        agent: Agent,
        observed_at: Instant,
        /// A new process of the agent the pane already had, not the first
        /// sighting of one: a restart, seen as an exit followed by the new
        /// process or as the agent's process group changing between polls.
        replaced_process: bool,
    },
    /// The command line of the agent process detection identified in a pane,
    /// read once per agent process so a restore can give it back its launch
    /// flags (fork issues 123, 127). `None` when the OS would not say.
    AgentLaunchObserved {
        pane_id: PaneId,
        agent: Agent,
        launch: Option<crate::agent_resume::AgentLaunchArgv>,
    },
    /// The current Codex input screen is visible during managed startup.
    CodexPromptObserved { pane_id: PaneId, ready: bool },
    /// How many background items the agent's screen lists (fork issue 172);
    /// sent when the count changes, 0 when the agent or its work is gone.
    BackgroundCountObserved { pane_id: PaneId, count: u8 },
    /// Fallback detector state changed in a pane.
    StateChanged {
        pane_id: PaneId,
        agent: Option<Agent>,
        state: AgentState,
        visible_blocker: bool,
        visible_working: bool,
        /// Working because of work the agent launched, not work it is doing;
        /// see `crate::detect::AgentDetection::background_work`.
        background_work: bool,
        /// Why the state is Blocked, from the matched detection rule; see
        /// `crate::detect::AgentDetection::blocked_reason`.
        blocked_reason: Option<crate::detect::BlockedReason>,
        process_exited: bool,
        observed_at: Instant,
    },
    /// The pane program reported a root status or relinquished status authority.
    ProgramStatusChanged {
        pane_id: PaneId,
        status: Option<ProgramStatus>,
        observed_at: Instant,
    },
    /// Hook-authoritative agent state was reported for a pane.
    HookStateReported {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        state: AgentState,
        message: Option<String>,
        seq: Option<u64>,
        session_ref: Option<crate::agent_resume::AgentSessionRef>,
    },
    /// A Codex naming job resolved the daemon thread a pane runs (naming
    /// runs on unix only).
    #[cfg(unix)]
    CodexThreadResolved { pane_id: PaneId, thread_id: String },
    /// Claude Code's own registry names the session of the Claude process in
    /// a pane (fork issue 511). Taken only by a pane with no session.
    ClaudeRegistrySessionObserved { pane_id: PaneId, session_id: String },
    /// Agent session identity was reported without state authority.
    AgentSessionReported {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        seq: Option<u64>,
        session_ref: Option<crate::agent_resume::AgentSessionRef>,
        session_start_source: Option<String>,
    },
    /// A reporter supplied the command that resumes its own session.
    AgentResumeReported {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        seq: Option<u64>,
        argv: Vec<String>,
    },
    /// A pane held by a self-reported agent is back at its idle shell.
    ReportedAgentShellReturned {
        pane_id: PaneId,
        observed_at: std::time::Instant,
    },
    /// Display-only agent metadata was reported for a pane.
    HookMetadataReported {
        pane_id: PaneId,
        source: String,
        agent_label: Option<String>,
        applies_to_source: Option<String>,
        title: Option<String>,
        display_agent: Option<String>,
        state_labels: std::collections::HashMap<String, String>,
        clear_title: bool,
        clear_display_agent: bool,
        clear_state_labels: bool,
        seq: Option<u64>,
        ttl: Option<std::time::Duration>,
    },
    /// A source reported (or ended) a hint that the agent waits on the user.
    AgentHintReported {
        pane_id: PaneId,
        report: crate::terminal::AgentHintReport,
    },
    /// A pane's hint is due to be dropped (its time is up, or the screen no
    /// longer backs it).
    AgentHintExpired {
        pane_id: PaneId,
        now: std::time::Instant,
    },
    /// Hook authority was explicitly cleared for a pane.
    HookAuthorityCleared {
        pane_id: PaneId,
        source: Option<String>,
        seq: Option<u64>,
    },
    /// The current detected agent gracefully released this pane back to the shell.
    HookAgentReleased {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        known_agent: Option<Agent>,
        seq: Option<u64>,
    },
    /// `[experimental] runtime = "core"` is set but herdr-core cannot be used,
    /// so new panes run on the PTY (core-backend D1). Sent once per server.
    CoreUnavailable { reason: String },
    /// A core pane's core stopped answering (`since`, unix ms) or answers
    /// again (`None`); its program keeps running (core-phase3 D1a).
    CoreUnreachable { pane_id: PaneId, since: Option<u64> },
    /// A core pane's grid took a size core sent in its stream (fork issue
    /// 523), on the pane's parser thread: the terminal's facts changed.
    CoreGridSized { pane_id: PaneId },
    /// Herdr Core kept ending panes, so the server gave up on it: no more
    /// core starts, panes resume on the PTY (core-phase3 D3a).
    #[cfg(unix)]
    CoreGaveUp,
    /// A fact from the core label subscription (openspec/changes/core-phase4,
    /// D11).
    #[cfg(unix)]
    CoreLabels(crate::pane::CoreFact),
    /// What core says about another viewer of one of this session's
    /// terminals: the size it gave it (the pane's grid follows, rex-viewer
    /// D3) or what a person typed through it (the draft guard, D7).
    #[cfg(unix)]
    CoreViewer(crate::pane::CoreViewerFact),
    /// The core of `session` herdr connected to was started over SSH
    /// (core-phase3 D7). Sent once per core process.
    #[cfg(unix)]
    CoreStartedOverSsh { session: String },
    /// Saved panes wait for the core of `session`, which is down, and this
    /// server did not get it to run (fork issue 639). Sent once per server.
    #[cfg(unix)]
    CoreNotStarted {
        session: String,
        why: CoreNotStarted,
    },
    /// The resume worker's answer for one suspended pane (core-phase3 D2).
    PaneResumed {
        pane_id: PaneId,
        terminal_id: crate::terminal::TerminalId,
        outcome: ResumeOutcome,
    },
    /// The thread that stops a moved pane's agent has finished (fork issue 302).
    IdleMoveStopped { pane_id: PaneId, serial: u64 },
    /// Of the core sessions panes wait for, the ones that answered a probe
    /// (core-phase3 D1b).
    #[cfg(unix)]
    CoreSessionsAnswered { sessions: Vec<String> },
    /// What a `pane.orphan.adopt` worker found (fork issue 347): the loop
    /// adds the pane that shows it and answers the request.
    #[cfg(unix)]
    CoreOrphanFound(Box<CoreOrphanFound>),
    /// What the server's poll, or a dialer of its own, found of the core
    /// machines its panes run on (core-phase5 D5).
    #[cfg(unix)]
    CoreMachines {
        probes: Vec<crate::core_machine::panes::Probe>,
    },
    /// What a view server's watcher found of its machine (core-phase5 D6).
    #[cfg(unix)]
    View(crate::view::watch::ViewEvent),
    /// `[experimental] pane_jobs` is on but a pane started without its own
    /// launchd job (fork issue 288). Sent once per server.
    PaneJobsUnavailable { reason: String },
    /// A new version is available through the active installation manager.
    UpdateReady {
        version: String,
        install_command: String,
    },
    /// Remote agent detection manifest update check finished.
    AgentDetectionManifestsUpdated {
        updated: Vec<crate::detect::manifest_update::ManifestUpdateCommit>,
        activated: Vec<crate::detect::Agent>,
        status: crate::detect::manifest_update::ManifestUpdateStatus,
    },
    /// A pane child emitted one or more executable BEL characters.
    /// The host-facing process forwards them to its outer terminal.
    TerminalBell { pane_id: PaneId, count: u16 },
    /// A pane child emitted a valid OSC 52 clipboard write, or herdr copied
    /// text itself. The main loop re-emits it through herdr's own clipboard
    /// writer. `source_pane` is the pane the text came from, when there is
    /// one, so the feedback can show there (fork issue 129).
    ClipboardWrite {
        content: Vec<u8>,
        source_pane: Option<PaneId>,
    },
    /// A pane child reported its shell current directory through terminal
    /// metadata such as OSC 7.
    TerminalCwdReported {
        pane_id: PaneId,
        cwd: std::path::PathBuf,
    },
    /// Background git status refresh completed for workspaces.
    GitStatusRefreshed {
        results: Vec<WorkspaceGitStatus>,
        cache_updates: Vec<(std::path::PathBuf, GitStatusCacheEntry)>,
    },
    /// The same worker looked at the folders where agents work.
    AgentRepositoriesFound {
        found: crate::app::agent_repositories::FoundRepositories,
    },
    /// Background validation of a saved membership after session restore.
    RestoredWorktreeSpaceChecked {
        workspace_id: String,
        expected: crate::workspace::WorktreeSpaceMembership,
        valid: bool,
    },
    /// A configured tab bar status command finished.
    TabBarCommandFinished {
        generation: u64,
        segment_index: usize,
        result: Result<Option<String>, String>,
    },
    /// A plugin action or event command finished.
    PluginCommandFinished {
        log_id: String,
        finished_unix_ms: u64,
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
        error: Option<String>,
    },
    /// Background `git worktree add` completed.
    WorktreeAddFinished(Box<WorktreeAddResult>),
    /// Background `git worktree remove` completed.
    WorktreeRemoveFinished(Box<WorktreeRemoveResult>),
    /// Background worktree discovery completed for an API list/open request.
    WorktreeReadFinished(Box<WorktreeReadResult>),
}
