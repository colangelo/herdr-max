use serde::{Deserialize, Serialize};

use super::agents::{AgentInfo, AgentMessageMode, AgentMessageNote};
use super::common::{ClientWindowTitleReason, NotificationShowReason};
use super::events::EventEnvelope;
use super::integrations::{
    IntegrationInstallResult, IntegrationTarget, IntegrationUninstallResult,
};
use super::panes::{
    LayoutDescription, PaneEdgesResult, PaneFocusDirectionResult, PaneInfo, PaneLayoutSnapshot,
    PaneMoveResult, PaneNeighborResult, PaneProcessInfo, PaneReadResult, PaneResizeResult,
    PaneSwapResult, PaneTextPoint, PaneTextRange, PaneZoomResult,
};
use super::plugins::{
    InstalledPluginInfo, PluginActionInfo, PluginCommandLogInfo, PluginInvocationContext,
    PluginPaneInfo,
};
use super::server::{MacosServicesInfo, ServerCapabilities};
use super::session::SessionSnapshot;
use super::tabs::TabInfo;
use super::workspaces::WorkspaceInfo;
use super::worktrees::{WorktreeInfo, WorktreeSourceInfo};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SuccessResponse {
    pub id: String,
    pub result: ResponseResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ErrorResponse {
    pub id: String,
    pub error: ErrorBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponseResult {
    Pong {
        version: String,
        protocol: u32,
        #[serde(default)]
        capabilities: Option<ServerCapabilities>,
        /// Short host name of the machine running the server. Absent when the
        /// OS lookup fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hostname: Option<String>,
        /// Path of the binary the server runs, so an attached client left on
        /// an older build can re-exec onto it after a live update. Absent when
        /// the OS lookup fails or on an older server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exe: Option<String>,
        /// What the server reaches of macOS services. Absent off macOS and on
        /// an older server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        macos_services: Option<MacosServicesInfo>,
        /// `gave_up` once Herdr Core kept ending panes and the server stopped
        /// using it until a config reload. Absent otherwise and on an older
        /// server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        core: Option<String>,
    },
    SessionSnapshot {
        snapshot: Box<SessionSnapshot>,
    },
    WorkspaceInfo {
        workspace: WorkspaceInfo,
    },
    WorkspaceCreated {
        workspace: WorkspaceInfo,
        tab: TabInfo,
        root_pane: PaneInfo,
    },
    WorkspaceList {
        workspaces: Vec<WorkspaceInfo>,
    },
    WorktreeList {
        source: WorktreeSourceInfo,
        worktrees: Vec<WorktreeInfo>,
    },
    WorktreeCreated {
        workspace: WorkspaceInfo,
        tab: TabInfo,
        root_pane: PaneInfo,
        worktree: WorktreeInfo,
    },
    WorktreeOpened {
        workspace: WorkspaceInfo,
        tab: TabInfo,
        root_pane: PaneInfo,
        worktree: WorktreeInfo,
        already_open: bool,
    },
    WorktreeRemoved {
        workspace_id: String,
        path: String,
        forced: bool,
    },
    TabInfo {
        tab: TabInfo,
    },
    TabCreated {
        tab: TabInfo,
        root_pane: PaneInfo,
    },
    TabList {
        tabs: Vec<TabInfo>,
    },
    AgentInfo {
        agent: AgentInfo,
    },
    AgentStarted {
        agent: AgentInfo,
        argv: Vec<String>,
    },
    AgentPrompted {
        agent: AgentInfo,
    },
    /// Answer to `agent.message`: how the text went out.
    AgentMessaged {
        agent: AgentInfo,
        delivery: AgentMessageMode,
        /// Typed: the number of writes the text went out in.
        pieces: usize,
        /// Typed: whether Enter was pressed after the text.
        enter_sent: bool,
        /// Whether the agent was interrupted first.
        interrupted: bool,
        /// A note: what the note command reported.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<AgentMessageNote>,
    },
    AgentList {
        agents: Vec<AgentInfo>,
    },
    AgentView {
        active: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    PaneInfo {
        pane: PaneInfo,
    },
    PaneList {
        panes: Vec<PaneInfo>,
    },
    PaneCurrent {
        pane: PaneInfo,
    },
    PaneSwap {
        swap: PaneSwapResult,
    },
    PaneMove {
        move_result: PaneMoveResult,
    },
    PaneZoom {
        zoom: PaneZoomResult,
    },
    PaneLayout {
        layout: PaneLayoutSnapshot,
    },
    PaneProcessInfo {
        process_info: PaneProcessInfo,
    },
    LayoutExport {
        layout: LayoutDescription,
    },
    LayoutApply {
        layout: LayoutDescription,
    },
    LayoutSplitRatioSet {
        layout: LayoutDescription,
    },
    LayoutBalanced {
        layout: LayoutDescription,
    },
    LayoutPresetApplied {
        layout: LayoutDescription,
    },
    PaneNeighbor {
        neighbor: PaneNeighborResult,
    },
    PaneEdges {
        edges: PaneEdgesResult,
    },
    PaneFocusDirection {
        focus: PaneFocusDirectionResult,
    },
    PaneResize {
        resize: PaneResizeResult,
    },
    PaneRead {
        read: PaneReadResult,
    },
    PaneSelection {
        pane_id: String,
        text: String,
    },
    PaneCopyMotion {
        pane_id: String,
        cursor: PaneTextPoint,
        content_revision: u64,
    },
    PaneCopySearch {
        pane_id: String,
        content_revision: u64,
        matches: Vec<PaneTextRange>,
        total: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_global: Option<u64>,
    },
    AgentExplain {
        explain: serde_json::Value,
    },
    SubscriptionStarted {},
    WaitMatched {
        event: EventEnvelope,
    },
    OutputMatched {
        pane_id: String,
        revision: u64,
        matched_line: Option<String>,
        read: PaneReadResult,
    },
    NotificationShow {
        shown: bool,
        reason: NotificationShowReason,
        /// Its entry in the notification log, for `notification.mark_seen`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
    NotificationList {
        notifications: Vec<super::notifications::NotificationInfo>,
        unread_count: u64,
    },
    PaneMarkSeen {
        changed: u32,
    },
    NotificationMarkSeen {
        changed: bool,
        unread_count: u64,
    },
    NotificationCleared {
        cleared: u64,
    },
    TodoList {
        todos: Vec<super::todos::TodoInfo>,
    },
    Todo {
        todo: super::todos::TodoInfo,
    },
    TodoCleared {
        removed: u32,
    },
    TaskList {
        tasks: Vec<super::tasks::TaskInfo>,
        store: super::tasks::TaskStoreInfo,
    },
    /// One task. After a write, `write_id` names it and `pending` is true: the
    /// outcome arrives later as `task.changed`.
    Task {
        task: Box<super::tasks::TaskInfo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        write_id: Option<String>,
        #[serde(default, skip_serializing_if = "super::is_false")]
        pending: bool,
    },
    /// The report of `task.migrate_todos`.
    TodoMigration {
        report: Box<super::tasks::TodoMigrationReport>,
    },
    /// How a write fared: waiting for the store (and whether it is saved on
    /// disk yet), or ended with an outcome.
    TaskWrite {
        write_id: String,
        pending: bool,
        saved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<super::tasks::TaskOutcomeInfo>,
    },
    TaskConflicts {
        conflicts: Vec<super::tasks::TaskConflictInfo>,
    },
    IssueList {
        issues: Vec<super::tasks::IssueInfo>,
        /// How many issues match, before `limit` and `offset`.
        total: u64,
        projects: Vec<super::tasks::IssueProjectInfo>,
        mirror: super::tasks::MirrorInfo,
        /// Present when the request named a `pane`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<super::tasks::IssueRepoInfo>,
    },
    AskList {
        asks: Vec<super::tasks::AskInfo>,
        /// How many rows match, before `limit` and `offset`.
        total: u64,
        mirror: super::tasks::MirrorInfo,
    },
    /// How an `ask.answer_task` ended. `state` is `saved`, `taken_back`,
    /// `conflict` (the row changed, or has another answer), `refused`,
    /// `bus_down`, `timeout` or `failed`; only the first two changed the row.
    AskTaskAnswered {
        key: String,
        state: String,
        /// Why it did not work, in the words of the asks desk's tool.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// The row's answer after the call.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
    },
    /// A `task.resolve_conflict` that was taken: how it ended arrives later as
    /// `task.changed`, under this ticket.
    TaskResolving {
        ticket: u64,
    },
    /// A forced close: the open todos of every pane it closed.
    Closed {
        closed_todos: Vec<super::todos::ClosedPaneTodos>,
    },
    /// `pane.orphan.list`: this session's herdr-core terminals no pane shows.
    PaneOrphanList {
        orphans: Vec<super::common::PaneOrphanInfo>,
    },
    /// `pane.respawn_if_idle`: whether the pane moved, else every reason it
    /// did not (core-phase3 D9).
    PaneRespawnIfIdle {
        moved: bool,
        refusals: Vec<super::common::PaneMoveRefusal>,
    },
    /// `pane.redraw`: how many panes were asked to repaint (fork issue 522).
    PaneRedrawn {
        panes: usize,
    },
    /// `pane.scroll_to_bottom`: whether the view was scrolled up. An agent's
    /// own view moves a moment later; ask again to see that it did
    /// (fork issue 619).
    PaneScrolledToBottom {
        was_scrolled_up: bool,
    },
    /// A forced respawn: the process it stopped, if one was running, and the
    /// open todos the pane still carries.
    Respawned {
        stopped_process: Option<super::todos::StoppedProcess>,
        open_todos: Vec<super::todos::TodoInfo>,
    },
    ClientWindowTitle {
        changed: bool,
        reason: ClientWindowTitleReason,
    },
    ClientList {
        clients: Vec<super::clients::ClientInfo>,
    },
    IntegrationList {
        integrations: Vec<super::integrations::IntegrationInfo>,
    },
    IntegrationInstall {
        target: IntegrationTarget,
        details: IntegrationInstallResult,
    },
    IntegrationUninstall {
        target: IntegrationTarget,
        details: IntegrationUninstallResult,
    },
    AgentManifestReload {
        manifests: Vec<AgentManifestInfo>,
    },
    AgentManifestStatus {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_check_unix: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_result: Option<String>,
        manifests: Vec<AgentManifestInfo>,
    },
    PluginLinked {
        plugin: InstalledPluginInfo,
    },
    PluginList {
        plugins: Vec<InstalledPluginInfo>,
    },
    PluginUnlinked {
        plugin_id: String,
        removed: bool,
    },
    PluginEnabled {
        plugin: InstalledPluginInfo,
    },
    PluginDisabled {
        plugin: InstalledPluginInfo,
    },
    PluginActionList {
        actions: Vec<PluginActionInfo>,
    },
    PluginActionInvoked {
        action: PluginActionInfo,
        context: PluginInvocationContext,
        log: PluginCommandLogInfo,
    },
    PaneLinkResolved {
        regions: Vec<super::panes::PaneLinkRegion>,
    },
    PaneLinkActivated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        handled: bool,
    },
    PluginLogList {
        logs: Vec<PluginCommandLogInfo>,
    },
    PluginPaneOpened {
        plugin_pane: PluginPaneInfo,
    },
    PluginPaneFocused {
        plugin_pane: PluginPaneInfo,
    },
    PluginPaneClosed {
        pane_id: String,
    },
    ConfigReload {
        status: crate::config::ConfigReloadStatus,
        diagnostics: Vec<String>,
    },
    /// Acknowledgement for the client-shell surface interest lease. This method is new on the
    /// endpoint protocol, so its revision-bearing result can establish an activation floor.
    ClientShellSurfaceSet {
        active: bool,
        projection_revision: u64,
    },
    /// Answer to a `pane.report_agent_session` that was well formed but changed
    /// nothing, so a caller can tell it from the plain `ok` of an applied report.
    /// `reason` is `kept_existing_session` when the pane's current session
    /// stays (a `startup` report may not replace it) or `stale_report` when a
    /// newer report from the same source already won.
    ReportNotApplied {
        reason: String,
    },
    Ok {},
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentManifestInfo {
    pub agent: String,
    pub source: String,
    pub source_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_remote_version: Option<String>,
    pub local_override_shadowing_remote: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_update_result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_update_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_last_checked_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}
