use std::collections::HashMap;
use std::path::PathBuf;

use ratatui::layout::Direction;
use serde::{Deserialize, Serialize};

use crate::layout::Node;
use crate::terminal::TerminalRuntimeRegistry;
use crate::workspace::Workspace;

/// Current snapshot format version.
pub(super) const SNAPSHOT_VERSION: u32 = 3;

/// Serializable snapshot of the entire herdr session.
#[derive(Serialize, Deserialize)]
pub struct SessionSnapshot {
    /// Format version — used to detect incompatible changes.
    #[serde(default)]
    pub version: u32,
    pub workspaces: Vec<WorkspaceSnapshot>,
    pub active: Option<usize>,
    pub selected: usize,
    #[serde(default)]
    pub sidebar_width: Option<u16>,
    #[serde(default)]
    pub sidebar_section_split: Option<f32>,
    #[serde(default)]
    pub collapsed_space_keys: std::collections::HashSet<String>,
    /// The last client size, (cols, rows), a server with no client attached
    /// lays panes out at. Optional and additive, so builds on either side of
    /// it read each other's files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_client_size: Option<(u16, u16)>,
}

impl SessionSnapshot {
    /// The stored client size if it is one worth using: a missing, zero or
    /// below-floor size falls back to the configured headless size.
    pub fn remembered_client_size(&self) -> Option<(u16, u16)> {
        self.last_client_size
            .and_then(crate::app::state::rememberable_client_size)
    }
}

#[derive(Serialize, Deserialize)]
pub struct SessionHistorySnapshot {
    /// Format version follows the matching session snapshot version.
    #[serde(default)]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_fingerprint: Option<String>,
    pub workspaces: Vec<WorkspaceHistorySnapshot>,
}

#[derive(Serialize, Deserialize)]
pub struct WorkspaceHistorySnapshot {
    pub tabs: Vec<TabHistorySnapshot>,
}

#[derive(Serialize, Deserialize)]
pub struct TabHistorySnapshot {
    pub panes: HashMap<u32, PaneHistorySnapshot>,
}

#[derive(Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub custom_name: Option<String>,
    pub identity_cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_space: Option<crate::workspace::WorktreeSpaceMembership>,
    /// The space's pin (fork issue 148); absent in older files: not pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_order: Option<u64>,
    /// The space's icon and colour (fork issue 528); absent in older files
    /// and for a space without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<crate::workspace::SpaceAppearance>,
    #[serde(default)]
    pub public_pane_numbers: HashMap<u32, usize>,
    #[serde(default)]
    pub next_public_pane_number: usize,
    #[serde(default)]
    pub public_tab_numbers: Vec<usize>,
    #[serde(default)]
    pub next_public_tab_number: usize,
    pub tabs: Vec<TabSnapshot>,
    #[serde(default)]
    pub active_tab: usize,
}

#[derive(Deserialize)]
struct LegacyWorkspaceSnapshot {
    #[serde(default)]
    custom_name: Option<String>,
    layout: LayoutSnapshot,
    panes: HashMap<u32, PaneSnapshot>,
    zoomed: bool,
    #[serde(default)]
    focused: Option<u32>,
    #[serde(default)]
    root_pane: Option<u32>,
}

#[derive(Serialize, Deserialize)]
pub struct TabSnapshot {
    #[serde(default)]
    pub custom_name: Option<String>,
    pub layout: LayoutSnapshot,
    pub panes: HashMap<u32, PaneSnapshot>,
    pub zoomed: bool,
    #[serde(default)]
    pub focused: Option<u32>,
    #[serde(default)]
    pub root_pane: Option<u32>,
}

#[derive(Serialize, Deserialize)]
pub struct PaneSnapshot {
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_agent_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session: Option<PaneAgentSessionSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_resume: Option<PaneAgentResumeSnapshot>,
    /// Launch-only flags of the pane's agent, added to its resume command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_launch: Option<PaneAgentLaunchSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_argv: Option<Vec<String>>,
    /// Pane todos, in stored (insertion) order. Omitted for panes with no
    /// todos so sessions written before this field keep serializing identically.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<PaneTodoSnapshot>,
    #[serde(
        default = "default_next_todo_id",
        skip_serializing_if = "is_initial_todo_id"
    )]
    pub next_todo_id: u64,
    /// When input from a user or caller last reached the pane, in unix ms.
    /// Absent when none was recorded, including every session saved before
    /// this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_input_at_ms: Option<i64>,
    /// `last_input_at_ms` for keystrokes and pastes typed in an attached
    /// client only. Absent in older files and when no person has typed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_human_input_at_ms: Option<i64>,
    /// The agent's last change of state (fork issue 633). Absent in older files
    /// and for a pane without an agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_state_change: Option<crate::terminal::state_change::SavedStateChange>,
    /// The agent's pin (fork issue 148); absent in older files: not pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_order: Option<u64>,
    /// Public ids the pane had before it moved to another space. A shell in
    /// the pane still exports the id it started under, so its hooks report
    /// with it; keeping these across a restart or a handoff keeps those
    /// reports landing. Omitted when the pane never moved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub former_public_ids: Vec<String>,
    /// The pane's stable key. Absent in sessions saved before it existed; the
    /// restore then keeps the key the terminal was just given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_key: Option<String>,
    /// The run the pane was started for (`HERDR_RUN_ID`), when it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The pane's program in herdr-core, for the next server to attach to
    /// (core-backend D10). Absent for a PTY pane and in older files; an
    /// older build ignores it and starts the pane fresh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_terminal: Option<PaneCoreTerminalSnapshot>,
    /// The program of a pane on a core machine (core-phase5 D5): its
    /// session, its address with the machine (`host-b/t7`) and its folder
    /// there, never a pid. Saved here and never in `core_terminal`, so a
    /// build from before machine panes sees no link at all: it neither
    /// holds the pane nor searches this Mac's terminals for one labelled
    /// with the pane's id, which it would attach. Absent for a pane on this
    /// Mac and in older files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_machine_terminal: Option<PaneCoreTerminalSnapshot>,
    /// A pane the session or a move suspended outside herdr-core, with the
    /// programs its resume waits for (fork issue 369, core-phase3 D2), so a
    /// restore or live handoff does not start it beside an old program that
    /// may still run. A core pane's link carries its programs instead.
    /// Absent for every other pane and in older files; an older build
    /// ignores it and starts the pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspension: Option<PaneSuspensionSnapshot>,
}

impl PaneSnapshot {
    /// The pane's saved program in herdr-core: on this Mac's core from
    /// `core_terminal`, on a machine from `core_machine_terminal`. A machine
    /// link whose address names no machine is no link: it is never taken for
    /// a terminal of this Mac.
    pub(crate) fn core_link(&self) -> Option<&PaneCoreTerminalSnapshot> {
        self.core_terminal.as_ref().or_else(|| {
            self.core_machine_terminal
                .as_ref()
                .filter(|saved| saved.link().machine().is_some())
        })
    }

    /// The folder of this Mac the pane has, where a start here would run:
    /// its saved `cwd`. `None` for a pane on a core machine, whose folder is
    /// the machine's (`machine_cwd`, far metadata that is never a folder of
    /// this Mac, whatever the save says; security review M1, M6), and for
    /// the machine pane `cwd` no host has, saved without its link by a
    /// build that dropped it (third read, finding 3).
    pub(crate) fn local_cwd(&self) -> Option<&std::path::Path> {
        let on_machine = self
            .core_link()
            .is_some_and(|saved| saved.link().machine().is_some());
        (!on_machine && !is_machine_pane_cwd(&self.cwd)).then_some(self.cwd.as_path())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneCoreTerminalSnapshot {
    pub session: String,
    pub address: String,
    /// The program's pid and start token as recorded at attach, so a restore
    /// can tell a gone program from an unreachable core (core-phase3 D1b).
    /// Absent in older files and when core gave no pid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_started: Option<u64>,
    /// The agent detection saw in the program, so a restore does not take
    /// a dead wrapper for a gone agent (security review M3, Sol H6). Absent
    /// in older files and when detection saw none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pid_started: Option<u64>,
    /// The folder of a pane on a core machine, there (core-phase5 D5),
    /// saved in `core_machine_terminal`. Its pane's `cwd` is then
    /// `MACHINE_PANE_CWD`, a folder no host has, so a build from before
    /// machine panes, which would start the pane on this Mac in its `cwd`,
    /// shows "Saved directory is unavailable" instead. Absent for a pane on
    /// this Mac and in older files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_cwd: Option<PathBuf>,
    /// The `herdr.launch` label of the pane's run, which its terminal must
    /// show before a restore attaches it: on a core machine (core-phase5
    /// security review M2), and on this Mac since fork issue 320, where an
    /// older build ignores it. Absent in older files and when core showed
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<String>,
    /// The pid core reported for a pane on a core machine, the machine's
    /// own, saved in `core_machine_terminal`: a restore attaches only a
    /// terminal there that shows it (fork issue 320). Never a pid of this
    /// Mac. Absent for a pane on this Mac and in older files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub far_pid: Option<u32>,
}

/// The saved `cwd` of a pane on a core machine: below `/dev/null`, a
/// character device, so no folder by that name can exist (core-phase5 D5).
pub(crate) const MACHINE_PANE_CWD: &str = "/dev/null/herdr-pane-on-a-core-machine";

fn is_machine_pane_cwd(cwd: &std::path::Path) -> bool {
    cwd == std::path::Path::new(MACHINE_PANE_CWD)
}

impl PaneCoreTerminalSnapshot {
    pub(crate) fn from_link(link: crate::pane::CoreTerminalLink) -> Self {
        Self {
            session: link.session,
            address: link.address,
            pid: link.program.map(|program| program.pid),
            pid_started: link.program.map(|program| program.started),
            agent_pid: link.agent.map(|agent| agent.pid),
            agent_pid_started: link.agent.map(|agent| agent.started),
            machine_cwd: None,
            launch: link.launch,
            far_pid: None,
        }
    }

    /// The saved link of a pane on a core machine: no pids of this Mac (the
    /// machine's pid goes in `far_pid` only), its folder there when known
    /// (never the `cwd` no host has, third read finding 3) and its launch.
    pub(crate) fn on_machine(link: crate::pane::CoreTerminalLink) -> Self {
        Self {
            session: link.session,
            address: link.address,
            pid: None,
            pid_started: None,
            agent_pid: None,
            agent_pid_started: None,
            machine_cwd: link.machine_cwd.filter(|cwd| !is_machine_pane_cwd(cwd)),
            launch: link.launch,
            far_pid: link.far_pid,
        }
    }

    pub(crate) fn link(&self) -> crate::pane::CoreTerminalLink {
        let identity = |pid: Option<u32>, started: Option<u64>| {
            pid.zip(started)
                .filter(|(pid, _)| *pid > 0)
                .map(|(pid, started)| crate::platform::ProgramIdentity { pid, started })
        };
        crate::pane::CoreTerminalLink {
            session: self.session.clone(),
            address: self.address.clone(),
            program: identity(self.pid, self.pid_started),
            agent: identity(self.agent_pid, self.agent_pid_started),
            launch: self.launch.clone(),
            far_pid: self.far_pid,
            machine_cwd: self
                .machine_cwd
                .clone()
                .filter(|cwd| !is_machine_pane_cwd(cwd)),
        }
    }
}

/// A suspended pane's cause and the programs its resume waits for (fork
/// issue 369): the pid and start token of the program it ran, and of the
/// agent detection saw in it. A program not recorded is absent, and a
/// restore takes it as one that may still run (core-phase3 D2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneSuspensionSnapshot {
    /// The API's `suspend_cause` name.
    #[serde(default)]
    pub cause: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_started: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pid_started: Option<u64>,
}

impl PaneSuspensionSnapshot {
    /// The record of a pane suspended outside herdr-core; `None` for a core
    /// pane, whose saved link carries its programs.
    pub(crate) fn of(suspension: &crate::terminal::state::Suspension) -> Option<Self> {
        suspension.core_link.is_none().then(|| Self {
            cause: suspension.cause.as_str().to_string(),
            pid: suspension.program.map(|program| program.pid),
            pid_started: suspension.program.map(|program| program.started),
            agent_pid: suspension.agent.map(|agent| agent.pid),
            agent_pid_started: suspension.agent.map(|agent| agent.started),
        })
    }

    /// The suspension as saved. A cause this build does not know (a newer
    /// build's) reads as `pane_job_ended`: the pane still waits for its
    /// programs.
    pub(crate) fn suspension(&self) -> crate::terminal::state::Suspension {
        let identity = |pid: Option<u32>, started: Option<u64>| {
            pid.zip(started)
                .filter(|(pid, _)| *pid > 0)
                .map(|(pid, started)| crate::platform::ProgramIdentity { pid, started })
        };
        let cause = crate::platform::SuspendCause::from_name(&self.cause)
            .unwrap_or(crate::platform::SuspendCause::PaneJobEnded);
        let mut suspension = crate::terminal::state::Suspension::new(cause);
        suspension.program = identity(self.pid, self.pid_started);
        suspension.agent = identity(self.agent_pid, self.agent_pid_started);
        suspension
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneTodoSnapshot {
    pub id: u64,
    pub text: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub priority: crate::terminal::todo::TodoPriority,
    /// Old raw pane id of the link target; remapped on restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_pane: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_label: Option<String>,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
    /// The task key the todo migration made of this todo (fork issue 241).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_to: Option<String>,
}

fn default_next_todo_id() -> u64 {
    1
}

fn is_initial_todo_id(id: &u64) -> bool {
    *id == default_next_todo_id()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneAgentResumeSnapshot {
    pub source: String,
    pub agent: String,
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneAgentLaunchSnapshot {
    pub agent: String,
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    /// `NAME=value` of carried environment variables (fork issue 248).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneAgentSessionSnapshot {
    pub source: String,
    pub agent: String,
    pub kind: crate::agent_resume::AgentSessionRefKind,
    pub value: String,
}

#[derive(Serialize, Deserialize)]
pub struct PaneHistorySnapshot {
    pub ansi: String,
    pub lines: usize,
}

/// Serializable BSP tree.
#[derive(Serialize, Deserialize)]
pub enum LayoutSnapshot {
    Pane(u32),
    Split {
        direction: DirectionSnapshot,
        ratio: f32,
        first: Box<LayoutSnapshot>,
        second: Box<LayoutSnapshot>,
    },
}

#[derive(Serialize, Deserialize)]
pub enum DirectionSnapshot {
    Horizontal,
    Vertical,
}

impl From<LegacyWorkspaceSnapshot> for WorkspaceSnapshot {
    fn from(snap: LegacyWorkspaceSnapshot) -> Self {
        let identity_cwd = legacy_identity_cwd(&snap);
        let tab = TabSnapshot {
            custom_name: None,
            layout: snap.layout,
            panes: snap.panes,
            zoomed: snap.zoomed,
            focused: snap.focused,
            root_pane: snap.root_pane,
        };

        Self {
            id: None,
            custom_name: snap.custom_name,
            identity_cwd,
            worktree_space: None,
            pin_order: None,
            appearance: None,
            public_pane_numbers: HashMap::new(),
            next_public_pane_number: 0,
            public_tab_numbers: Vec::new(),
            next_public_tab_number: 0,
            tabs: vec![tab],
            active_tab: 0,
        }
    }
}

#[derive(Deserialize)]
struct RawSessionSnapshot {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    workspaces: Vec<serde_json::Value>,
    #[serde(default)]
    active: Option<usize>,
    #[serde(default)]
    selected: usize,
    #[serde(default)]
    sidebar_width: Option<u16>,
    #[serde(default)]
    sidebar_section_split: Option<f32>,
    #[serde(default)]
    collapsed_space_keys: std::collections::HashSet<String>,
    /// Read loosely: an unreadable size is dropped, not a reason to lose the
    /// session.
    #[serde(default)]
    last_client_size: Option<serde_json::Value>,
}

/// A workspace entry that could not be read, kept apart so one bad entry
/// costs only itself (fork issue 417).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RejectedWorkspace {
    /// Position in the file's `workspaces` array.
    pub(super) index: usize,
    pub(super) error: String,
}

/// Where an index into the original workspace list lands once the rejected
/// entries are gone. `None` when the index named a rejected entry.
fn remap_index(index: usize, kept: &[bool]) -> Option<usize> {
    if !kept.get(index).copied().unwrap_or(false) {
        return None;
    }
    Some(kept[..index].iter().filter(|kept| **kept).count())
}

fn migrate_snapshot(raw: RawSessionSnapshot) -> (SessionSnapshot, Vec<RejectedWorkspace>) {
    let mut workspaces = Vec::new();
    let mut rejected = Vec::new();
    let mut kept = Vec::new();
    for (index, entry) in raw.workspaces.into_iter().enumerate() {
        match migrate_workspace(entry) {
            Ok(workspace) => {
                workspaces.push(workspace);
                kept.push(true);
            }
            Err(error) => {
                rejected.push(RejectedWorkspace { index, error });
                kept.push(false);
            }
        }
    }
    let (active, selected) = if rejected.is_empty() {
        (raw.active, raw.selected)
    } else {
        // A selection on a rejected entry falls to the entry now at that
        // place; restore clamps it to the list.
        let before_selected = kept[..raw.selected.min(kept.len())]
            .iter()
            .filter(|kept| **kept)
            .count();
        (
            raw.active.and_then(|index| remap_index(index, &kept)),
            remap_index(raw.selected, &kept).unwrap_or(before_selected),
        )
    };
    (
        SessionSnapshot {
            version: raw.version,
            workspaces,
            active,
            selected,
            sidebar_width: raw.sidebar_width,
            sidebar_section_split: raw.sidebar_section_split,
            collapsed_space_keys: raw.collapsed_space_keys,
            last_client_size: raw
                .last_client_size
                .and_then(|value| serde_json::from_value(value).ok()),
        },
        rejected,
    )
}

fn migrate_workspace(raw: serde_json::Value) -> Result<WorkspaceSnapshot, String> {
    if raw.get("identity_cwd").is_some() {
        return serde_json::from_value(raw).map_err(|e| e.to_string());
    }

    if raw.get("layout").is_some() {
        let legacy =
            serde_json::from_value::<LegacyWorkspaceSnapshot>(raw).map_err(|e| e.to_string())?;
        return Ok(legacy.into());
    }

    Err("workspace snapshot is neither current nor legacy format".to_string())
}

fn legacy_identity_cwd(snap: &LegacyWorkspaceSnapshot) -> PathBuf {
    let root_pane = snap
        .root_pane
        .or_else(|| first_pane_id_in_layout(&snap.layout));

    root_pane
        .and_then(|pane_id| snap.panes.get(&pane_id))
        .map(|pane| pane.cwd.clone())
        .or_else(|| {
            first_pane_id_in_layout(&snap.layout)
                .and_then(|pane_id| snap.panes.get(&pane_id))
                .map(|pane| pane.cwd.clone())
        })
        .or_else(|| {
            snap.panes
                .keys()
                .min()
                .and_then(|pane_id| snap.panes.get(pane_id))
                .map(|pane| pane.cwd.clone())
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| "/".into()))
}

fn first_pane_id_in_layout(layout: &LayoutSnapshot) -> Option<u32> {
    match layout {
        LayoutSnapshot::Pane(id) => Some(*id),
        LayoutSnapshot::Split { first, second, .. } => {
            first_pane_id_in_layout(first).or_else(|| first_pane_id_in_layout(second))
        }
    }
}

/// Capture the current app state into a serializable snapshot.
pub fn capture(
    workspaces: &[Workspace],
    terminals: &std::collections::HashMap<
        crate::terminal::TerminalId,
        crate::terminal::TerminalState,
    >,
    terminal_runtimes: &TerminalRuntimeRegistry,
    active: Option<usize>,
    selected: usize,
    last_client_size: Option<(u16, u16)>,
) -> SessionSnapshot {
    SessionSnapshot {
        version: SNAPSHOT_VERSION,
        workspaces: workspaces
            .iter()
            .map(|workspace| capture_workspace(workspace, terminals, terminal_runtimes))
            .collect(),
        active,
        selected,
        sidebar_width: None,
        sidebar_section_split: None,
        collapsed_space_keys: std::collections::HashSet::new(),
        last_client_size,
    }
}

/// Write each pane's former public ids (the ids a move left behind, see
/// `AppState::public_pane_id_aliases`) into `snapshot`, which was captured
/// from `workspaces`. Sorted, so an unchanged session saves identically.
pub fn record_former_public_ids(
    snapshot: &mut SessionSnapshot,
    workspaces: &[Workspace],
    aliases: &std::collections::HashMap<String, crate::layout::PaneId>,
) {
    for (former_id, pane_id) in aliases {
        let pane = workspaces
            .iter()
            .zip(snapshot.workspaces.iter_mut())
            .flat_map(|(workspace, ws_snap)| workspace.tabs.iter().zip(ws_snap.tabs.iter_mut()))
            .find(|(tab, _)| tab.panes.contains_key(pane_id))
            .and_then(|(_, tab_snap)| tab_snap.panes.get_mut(&pane_id.raw()));
        if let Some(pane) = pane {
            pane.former_public_ids.push(former_id.clone());
        }
    }
    for pane in snapshot
        .workspaces
        .iter_mut()
        .flat_map(|ws| ws.tabs.iter_mut())
        .flat_map(|tab| tab.panes.values_mut())
    {
        pane.former_public_ids.sort();
    }
}

fn capture_workspace(
    ws: &Workspace,
    terminals: &std::collections::HashMap<
        crate::terminal::TerminalId,
        crate::terminal::TerminalState,
    >,
    terminal_runtimes: &TerminalRuntimeRegistry,
) -> WorkspaceSnapshot {
    let tabs: Vec<_> = ws
        .tabs
        .iter()
        .map(|tab| capture_tab(tab, terminals, terminal_runtimes))
        .collect();
    let identity_cwd = tabs
        .first()
        .and_then(|tab| tab.root_pane.and_then(|id| tab.panes.get(&id)))
        .and_then(|pane| pane.local_cwd().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| ws.identity_cwd.clone());
    WorkspaceSnapshot {
        id: Some(ws.id.clone()),
        custom_name: ws.custom_name.clone(),
        identity_cwd,
        worktree_space: ws.worktree_space.clone(),
        pin_order: ws.pin_order,
        appearance: ws.appearance.clone(),
        public_pane_numbers: ws
            .public_pane_numbers
            .iter()
            .map(|(pane_id, number)| (pane_id.raw(), *number))
            .collect(),
        next_public_pane_number: ws.next_public_pane_number,
        public_tab_numbers: ws.tabs.iter().map(|tab| tab.number).collect(),
        next_public_tab_number: ws.next_public_tab_number,
        tabs,
        active_tab: ws.active_tab,
    }
}

fn capture_tab(
    tab: &crate::workspace::Tab,
    terminals: &std::collections::HashMap<
        crate::terminal::TerminalId,
        crate::terminal::TerminalState,
    >,
    terminal_runtimes: &TerminalRuntimeRegistry,
) -> TabSnapshot {
    let mut panes = HashMap::new();
    for id in tab.panes.keys() {
        let terminal_id = tab.terminal_id(*id);
        let terminal = terminal_id.and_then(|id| terminals.get(id));
        let cwd = terminal_id
            .and_then(|id| terminal_runtimes.get(id))
            .and_then(|runtime| runtime.cwd_for_persistence())
            .or_else(|| terminal.map(|terminal| terminal.cwd.clone()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| "/".into()));
        let label = terminal.and_then(|terminal| terminal.manual_label.clone());
        let (agent_name, managed_agent_kind) = terminal
            .filter(|terminal| !terminal.managed_agent_launch_pending())
            .map(|terminal| {
                (
                    terminal.agent_name.clone(),
                    terminal
                        .managed_agent_kind()
                        .map(|agent| crate::detect::agent_label(agent).to_string()),
                )
            })
            .unwrap_or_default();
        let launch_argv = terminal.and_then(|terminal| terminal.launch_argv.clone());
        let agent_session = terminal
            .and_then(|terminal| terminal.session_for_snapshot())
            .map(|(source, agent, kind, value)| PaneAgentSessionSnapshot {
                source,
                agent,
                kind,
                value,
            });
        let todos = terminal.map(capture_pane_todos).unwrap_or_default();
        let next_todo_id = terminal
            .map(|terminal| terminal.next_todo_id)
            .unwrap_or_else(default_next_todo_id);
        let last_input_at_ms = terminal.and_then(|terminal| {
            crate::terminal::pane_last_input_at_ms(terminal, terminal_runtimes.get(&terminal.id))
        });
        let last_human_input_at_ms = terminal.and_then(|terminal| {
            crate::terminal::pane_last_human_input_at_ms(
                terminal,
                terminal_runtimes.get(&terminal.id),
            )
        });
        let agent_state_change = terminal.and_then(|terminal| terminal.state_change_for_snapshot());
        let pin_order = terminal.and_then(|terminal| terminal.pin_order);
        let pane_key = terminal.map(|terminal| terminal.pane_key.clone());
        let run_id = terminal.and_then(|terminal| terminal.run_id.clone());
        // A pane without a runtime keeps the link it was suspended or
        // restored with, so the next restore still checks that terminal
        // before it starts anything (core-phase3 D1b).
        let link = terminal_id
            .and_then(|id| terminal_runtimes.get(id))
            .and_then(|runtime| runtime.core_terminal())
            .or_else(|| terminal.and_then(crate::terminal::state::TerminalState::held_core_link));
        // A pane on a core machine saves its link and folder apart from
        // `core_terminal` and a `cwd` no host has, so a build from before
        // machine panes neither starts it here nor attaches a terminal of
        // this Mac to it (D5). Its folder there comes with its link, never
        // from this Mac's state (security review M1).
        let (cwd, core_terminal, core_machine_terminal) = match link {
            Some(link) if link.machine().is_some() => (
                PathBuf::from(MACHINE_PANE_CWD),
                None,
                Some(PaneCoreTerminalSnapshot::on_machine(link)),
            ),
            link => (cwd, link.map(PaneCoreTerminalSnapshot::from_link), None),
        };
        // Saved while it lasts, so the next server keeps the pane suspended
        // while its old program may run (fork issue 369).
        let suspension = terminal
            .and_then(crate::terminal::state::TerminalState::suspension)
            .and_then(PaneSuspensionSnapshot::of);
        // A Claude pane's footer shows the model and effort it runs now; a hook
        // record older than that must not win (fork issue 144). Read from the
        // bottom of the buffer once per capture, only for a Claude record.
        let footer = terminal
            .and_then(|terminal| terminal.reported_resume_for_snapshot())
            .filter(|resume| resume.agent == "claude")
            .and_then(|_| terminal_runtimes.get(&terminal?.id))
            .map(|runtime| runtime.detection_text())
            .unwrap_or_default();
        let agent_resume = terminal
            .and_then(|terminal| terminal.reported_resume_for_snapshot())
            .map(|resume| PaneAgentResumeSnapshot {
                source: resume.source.clone(),
                agent: resume.agent.clone(),
                argv: crate::agent_resume::argv_with_live_footer(
                    &resume.agent,
                    &resume.argv,
                    &footer,
                ),
            });
        let agent_launch = terminal
            .and_then(|terminal| terminal.agent_launch_for_snapshot())
            .map(|record| PaneAgentLaunchSnapshot {
                agent: record.agent.clone(),
                flags: record.flags.clone(),
                started_at_ms: record.started_at_ms,
                env: record.env.clone(),
            });
        panes.insert(
            id.raw(),
            PaneSnapshot {
                cwd,
                label,
                agent_name,
                managed_agent_kind,
                agent_session,
                agent_resume,
                agent_launch,
                launch_argv,
                todos,
                next_todo_id,
                last_input_at_ms,
                last_human_input_at_ms,
                agent_state_change,
                pin_order,
                former_public_ids: Vec::new(),
                pane_key,
                run_id,
                core_terminal,
                core_machine_terminal,
                suspension,
            },
        );
    }
    TabSnapshot {
        custom_name: tab.custom_name.clone(),
        layout: capture_node(tab.layout.root()),
        panes,
        zoomed: tab.zoomed,
        focused: Some(tab.layout.focused().raw()),
        root_pane: Some(tab.root_pane.raw()),
    }
}

pub(super) fn layout_fingerprint(snapshot: &SessionSnapshot) -> Option<String> {
    use sha2::{Digest, Sha256};

    let mut value = serde_json::to_value(snapshot).ok()?;
    // Sets serialize as arrays; normalize their order as well as JSON object keys.
    let mut collapsed: Vec<_> = snapshot.collapsed_space_keys.iter().collect();
    collapsed.sort_unstable();
    value["collapsed_space_keys"] = serde_json::to_value(collapsed).ok()?;
    // A pane's suspension is left out: an older build drops it when it reads
    // the session, so the fingerprint it computes would not match and it
    // would discard every pane's history (fork issue 369). The layout it
    // fingerprints is the same either way. An older build drops the agent's
    // last change too.
    let panes = value
        .get_mut("workspaces")
        .and_then(serde_json::Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(|workspace| workspace.get_mut("tabs")?.as_array_mut())
        .flatten()
        .filter_map(|tab| tab.get_mut("panes")?.as_object_mut())
        .flat_map(|panes| panes.values_mut())
        .filter_map(serde_json::Value::as_object_mut);
    for pane in panes {
        pane.remove("suspension");
        pane.remove("agent_state_change");
    }
    let bytes = serde_json::to_vec(&value).ok()?;
    Some(format!("{:x}", Sha256::digest(bytes)))
}

/// Fingerprint of what a restore rebuilds: workspace ids, names, pins and
/// appearances, tab names and layouts, and each pane's name, pin and agent
/// (identity, session, resume and launch). Fields that change while the user works (cwd, last
/// input time, todos, selection, client size) are left out so the recovery
/// ring only takes a new entry when one of those changed.
pub(super) fn structure_fingerprint(snapshot: &SessionSnapshot) -> Option<String> {
    use sha2::{Digest, Sha256};

    let workspaces: Vec<_> = snapshot
        .workspaces
        .iter()
        .map(|workspace| {
            let tabs: Vec<_> = workspace
                .tabs
                .iter()
                .map(|tab| {
                    let mut panes: Vec<_> = tab.panes.iter().collect();
                    panes.sort_unstable_by_key(|(id, _)| **id);
                    let panes: Vec<_> = panes
                        .into_iter()
                        .map(|(id, pane)| {
                            serde_json::json!({
                                "id": id,
                                "label": pane.label,
                                "pin": pane.pin_order,
                                "agent_name": pane.agent_name,
                                "managed_agent_kind": pane.managed_agent_kind,
                                "agent_session": pane.agent_session,
                                "agent_resume": pane.agent_resume,
                                "agent_launch": pane.agent_launch,
                                "launch_argv": pane.launch_argv,
                            })
                        })
                        .collect();
                    serde_json::json!({
                        "name": tab.custom_name,
                        "layout": tab.layout,
                        "panes": panes,
                    })
                })
                .collect();
            let mut fingerprint = serde_json::json!({
                "id": workspace.id,
                "name": workspace.custom_name,
                "pin": workspace.pin_order,
                "tabs": tabs,
            });
            // Only a set appearance joins, so a session without one keeps the
            // fingerprint it had before the field existed.
            if let (Some(appearance), Some(object)) =
                (&workspace.appearance, fingerprint.as_object_mut())
            {
                object.insert("appearance".into(), serde_json::json!(appearance));
            }
            fingerprint
        })
        .collect();
    let bytes = serde_json::to_vec(&workspaces).ok()?;
    Some(format!("{:x}", Sha256::digest(bytes)))
}

/// Capture a pane's todos. The link target is stored as the pane's current raw
/// id, matching how the rest of the snapshot refers to panes; restore remaps it.
fn capture_pane_todos(terminal: &crate::terminal::TerminalState) -> Vec<PaneTodoSnapshot> {
    terminal
        .todos()
        .iter()
        .map(|todo| PaneTodoSnapshot {
            id: todo.id,
            text: todo.text.clone(),
            done: todo.done,
            priority: todo.priority,
            link_pane: todo
                .link
                .as_ref()
                .and_then(|link| link.pane)
                .map(|pane| pane.raw()),
            link_label: todo.link.as_ref().map(|link| link.label.clone()),
            created_at_unix: todo.created_at_unix,
            updated_at_unix: todo.updated_at_unix,
            migrated_to: todo.migrated_to.clone(),
        })
        .collect()
}

/// Capture pane screen history separately from the structural session snapshot.
pub fn capture_history(
    snapshot: &SessionSnapshot,
    workspaces: &[Workspace],
    terminal_runtimes: &TerminalRuntimeRegistry,
) -> SessionHistorySnapshot {
    SessionHistorySnapshot {
        version: SNAPSHOT_VERSION,
        layout_fingerprint: layout_fingerprint(snapshot),
        workspaces: workspaces
            .iter()
            .map(|workspace| WorkspaceHistorySnapshot {
                tabs: workspace
                    .tabs
                    .iter()
                    .map(|tab| TabHistorySnapshot {
                        panes: capture_tab_history(tab, terminal_runtimes),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn capture_tab_history(
    tab: &crate::workspace::Tab,
    terminal_runtimes: &TerminalRuntimeRegistry,
) -> HashMap<u32, PaneHistorySnapshot> {
    let mut panes = HashMap::new();
    for (id, pane) in &tab.panes {
        if let Some(history) = capture_pane_history(Some(pane), terminal_runtimes) {
            panes.insert(id.raw(), history);
        }
    }
    panes
}

fn capture_pane_history(
    pane: Option<&crate::pane::PaneState>,
    terminal_runtimes: &TerminalRuntimeRegistry,
) -> Option<PaneHistorySnapshot> {
    let ansi = terminal_runtimes
        .get(&pane?.attached_terminal_id)?
        .snapshot_history()?;
    let lines = ansi.lines().count();
    Some(PaneHistorySnapshot { ansi, lines })
}

pub(super) fn capture_node(node: &Node) -> LayoutSnapshot {
    match node {
        Node::Pane(id) => LayoutSnapshot::Pane(id.raw()),
        Node::Split {
            direction,
            ratio,
            first,
            second,
        } => LayoutSnapshot::Split {
            direction: match direction {
                Direction::Horizontal => DirectionSnapshot::Horizontal,
                Direction::Vertical => DirectionSnapshot::Vertical,
            },
            ratio: *ratio,
            first: Box::new(capture_node(first)),
            second: Box::new(capture_node(second)),
        },
    }
}

/// Whether this build can read a snapshot of `version`: the same or older.
#[cfg(unix)]
pub fn snapshot_version_supported(version: u32) -> bool {
    version <= SNAPSHOT_VERSION
}

/// Read a session file, keeping every workspace that parses. Entries that do
/// not are reported, never dropped silently. A file that is not a session at
/// all, or is from a newer build, is still an error.
pub(super) fn parse_snapshot_partial(
    content: &str,
) -> Result<(SessionSnapshot, Vec<RejectedWorkspace>), String> {
    let raw = serde_json::from_str::<RawSessionSnapshot>(content).map_err(|e| e.to_string())?;
    if raw.version > SNAPSHOT_VERSION {
        return Err(format!(
            "snapshot version {} is newer than supported {}",
            raw.version, SNAPSHOT_VERSION
        ));
    }
    Ok(migrate_snapshot(raw))
}

/// The whole file or nothing: any rejected workspace is an error.
#[cfg(test)]
pub(super) fn parse_snapshot(content: &str) -> Result<SessionSnapshot, String> {
    let (snapshot, rejected) = parse_snapshot_partial(content)?;
    match rejected.first() {
        Some(first) => Err(first.error.clone()),
        None => Ok(snapshot),
    }
}

pub(super) fn parse_history_snapshot(content: &str) -> Result<SessionHistorySnapshot, String> {
    let snapshot =
        serde_json::from_str::<SessionHistorySnapshot>(content).map_err(|e| e.to_string())?;
    if snapshot.version > SNAPSHOT_VERSION {
        return Err(format!(
            "history snapshot version {} is newer than supported {}",
            snapshot.version, SNAPSHOT_VERSION
        ));
    }
    Ok(snapshot)
}

pub(super) fn snapshot_file_version(content: &str) -> Option<u32> {
    #[derive(Deserialize)]
    struct Header {
        version: u32,
    }
    serde_json::from_str::<Header>(content)
        .ok()
        .map(|header| header.version)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    /// #111: a session saved before panes carried former ids reads as if no
    /// pane ever moved, and a pane that never moved saves no field.
    #[test]
    fn a_pane_without_former_ids_reads_and_saves_unchanged() {
        let json = r#"{"cwd":"/tmp","next_todo_id":1}"#;
        let pane: PaneSnapshot = serde_json::from_str(json).expect("an old pane reads");
        assert!(pane.former_public_ids.is_empty());
        let saved = serde_json::to_string(&pane).expect("saves");
        assert!(!saved.contains("former_public_ids"), "{saved}");
    }
    use std::path::PathBuf;

    use ratatui::layout::{Direction, Rect};

    use super::*;
    use crate::app::{AppState, Mode};
    use crate::layout::NavDirection;
    use crate::workspace::Workspace;

    fn session_fixture(name: &str) -> &'static str {
        match name {
            "current-herdr" => {
                include_str!("../../tests/fixtures/session/current-herdr-session.json")
            }
            "current-herdr-dev" => {
                include_str!("../../tests/fixtures/session/current-herdr-dev-session.json")
            }
            "legacy-pre-tabs-v2" => {
                include_str!("../../tests/fixtures/session/legacy-pre-tabs-v2.json")
            }
            other => panic!("unknown session fixture: {other}"),
        }
    }

    fn test_session_path(name: &str) -> String {
        std::env::current_dir()
            .unwrap()
            .join(name)
            .display()
            .to_string()
    }

    fn state_with_workspaces(names: &[&str]) -> AppState {
        let mut state = AppState::test_new();
        state.workspaces = names.iter().map(|name| Workspace::test_new(name)).collect();
        state.ensure_test_terminals();
        if !state.workspaces.is_empty() {
            state.active = Some(0);
            state.selected = 0;
            state.mode = Mode::Terminal;
        }
        state
    }

    fn capture_from_state(state: &AppState) -> SessionSnapshot {
        let terminal_runtimes = TerminalRuntimeRegistry::new();
        capture_from_state_with_runtimes(state, &terminal_runtimes)
    }

    fn capture_from_state_with_runtimes(
        state: &AppState,
        terminal_runtimes: &TerminalRuntimeRegistry,
    ) -> SessionSnapshot {
        capture(
            &state.workspaces,
            &state.terminals,
            terminal_runtimes,
            state.active,
            state.selected,
            state.last_client_size,
        )
    }

    fn capture_history_from_state_with_runtimes(
        state: &AppState,
        terminal_runtimes: &TerminalRuntimeRegistry,
    ) -> SessionHistorySnapshot {
        let snapshot = capture_from_state_with_runtimes(state, terminal_runtimes);
        capture_history(&snapshot, &state.workspaces, terminal_runtimes)
    }

    fn root_split_ratio(tab: &TabSnapshot) -> Option<f32> {
        match &tab.layout {
            LayoutSnapshot::Split { ratio, .. } => Some(*ratio),
            LayoutSnapshot::Pane(_) => None,
        }
    }

    #[test]
    fn managed_agent_snapshot_omits_pending_and_persists_active_ownership() {
        let mut state = state_with_workspaces(&["managed-snapshot"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let now = std::time::Instant::now();
        state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .begin_managed_agent(
                "reviewer".into(),
                crate::detect::Agent::Pi,
                now,
                std::time::Duration::ZERO,
                std::time::Duration::from_secs(1),
            );

        let pending = capture_from_state(&state);
        let pending_pane = &pending.workspaces[0].tabs[0].panes[&root.raw()];
        assert_eq!(pending_pane.agent_name, None);
        assert_eq!(pending_pane.managed_agent_kind, None);

        let terminal = state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_detected_state(
            Some(crate::detect::Agent::Pi),
            crate::detect::AgentState::Idle,
        );
        assert!(terminal.reconcile_managed_agent_at(now, false));
        let active = capture_from_state(&state);
        let active_pane = &active.workspaces[0].tabs[0].panes[&root.raw()];
        assert_eq!(active_pane.agent_name.as_deref(), Some("reviewer"));
        assert_eq!(active_pane.managed_agent_kind.as_deref(), Some("pi"));
    }

    #[test]
    fn layout_fingerprint_survives_json_round_trip() {
        let mut snapshot = parse_snapshot(include_str!(
            "../../tests/fixtures/session/current-herdr-session.json"
        ))
        .unwrap();
        snapshot.collapsed_space_keys = ["z", "a", "m"].map(String::from).into();
        let expected = layout_fingerprint(&snapshot).unwrap();
        for _ in 0..16 {
            snapshot = parse_snapshot(&serde_json::to_string(&snapshot).unwrap()).unwrap();
            assert_eq!(
                layout_fingerprint(&snapshot).as_deref(),
                Some(expected.as_str())
            );
        }
        snapshot.workspaces.swap(0, 1);
        assert_ne!(
            layout_fingerprint(&snapshot).as_deref(),
            Some(expected.as_str())
        );
    }

    /// Fork issues 369 and 633: a pane's suspension and its agent's last change
    /// leave the history fingerprint as it is, so an older build, which drops
    /// the fields, computes the same one and keeps the pane history.
    #[test]
    fn fields_an_older_build_drops_leave_the_history_fingerprint_as_it_is() {
        let mut snapshot = parse_snapshot(include_str!(
            "../../tests/fixtures/session/current-herdr-session.json"
        ))
        .unwrap();
        let without = layout_fingerprint(&snapshot).unwrap();
        let pane = snapshot.workspaces[0].tabs[0]
            .panes
            .values_mut()
            .next()
            .expect("a pane");
        pane.suspension = Some(PaneSuspensionSnapshot {
            cause: "pane_job_ended".into(),
            pid: Some(4100),
            pid_started: Some(1),
            agent_pid: None,
            agent_pid_started: None,
        });
        pane.agent_state_change = Some(crate::terminal::state_change::SavedStateChange {
            state: "idle".into(),
            seq: 3,
            at_ms: 1_790_000_000_123,
        });
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(json.contains("\"suspension\""), "{json}");
        assert!(json.contains("\"agent_state_change\""), "{json}");
        assert_eq!(
            layout_fingerprint(&snapshot).as_deref(),
            Some(without.as_str())
        );

        // As an older build reads it: without the field.
        let mut older: serde_json::Value = serde_json::from_str(&json).unwrap();
        for workspace in older["workspaces"].as_array_mut().unwrap() {
            for tab in workspace["tabs"].as_array_mut().unwrap() {
                for pane in tab["panes"].as_object_mut().unwrap().values_mut() {
                    let pane = pane.as_object_mut().unwrap();
                    pane.remove("suspension");
                    pane.remove("agent_state_change");
                }
            }
        }
        let older = parse_snapshot(&older.to_string()).unwrap();
        assert_eq!(
            layout_fingerprint(&older).as_deref(),
            Some(without.as_str())
        );
    }

    #[test]
    fn structure_fingerprint_ignores_activity_and_tracks_layout() {
        let base = parse_snapshot(include_str!(
            "../../tests/fixtures/session/current-herdr-session.json"
        ))
        .unwrap();
        let expected = structure_fingerprint(&base).unwrap();

        let mut busy = parse_snapshot(&serde_json::to_string(&base).unwrap()).unwrap();
        busy.selected += 1;
        busy.last_client_size = Some((321, 123));
        for pane in busy.workspaces[0].tabs[0].panes.values_mut() {
            pane.last_input_at_ms = Some(pane.last_input_at_ms.unwrap_or(0) + 60_000);
            pane.cwd = PathBuf::from("/elsewhere");
        }
        assert_eq!(
            structure_fingerprint(&busy).as_deref(),
            Some(expected.as_str())
        );
        assert_ne!(layout_fingerprint(&busy), layout_fingerprint(&base));

        let mut resized = parse_snapshot(&serde_json::to_string(&base).unwrap()).unwrap();
        let tab = &mut resized.workspaces[0].tabs[0];
        tab.layout = LayoutSnapshot::Split {
            direction: DirectionSnapshot::Horizontal,
            ratio: 0.5,
            first: Box::new(std::mem::replace(&mut tab.layout, LayoutSnapshot::Pane(0))),
            second: Box::new(LayoutSnapshot::Pane(u32::MAX)),
        };
        assert_ne!(
            structure_fingerprint(&resized).as_deref(),
            Some(expected.as_str())
        );

        let changed = |edit: &dyn Fn(&mut PaneSnapshot)| {
            let mut snapshot = parse_snapshot(&serde_json::to_string(&base).unwrap()).unwrap();
            let pane = snapshot.workspaces[0].tabs[0]
                .panes
                .values_mut()
                .next()
                .unwrap();
            edit(pane);
            structure_fingerprint(&snapshot).unwrap()
        };
        assert_ne!(
            changed(&|pane| pane.label = Some("renamed".into())),
            expected
        );
        assert_ne!(
            changed(&|pane| pane.launch_argv = Some(vec!["another-agent".into()])),
            expected
        );
        assert_ne!(
            changed(&|pane| pane.agent_name = Some("another".into())),
            expected
        );
    }

    #[test]
    fn round_trip_empty_session() {
        let snap = SessionSnapshot {
            version: SNAPSHOT_VERSION,
            workspaces: vec![],
            active: None,
            selected: 0,
            sidebar_width: Some(26),
            sidebar_section_split: Some(0.5),
            collapsed_space_keys: std::collections::HashSet::new(),
            last_client_size: None,
        };
        let json = serde_json::to_string(&snap).unwrap();
        let restored = parse_snapshot(&json).unwrap();
        assert!(restored.workspaces.is_empty());
        assert_eq!(restored.active, None);
        assert_eq!(restored.sidebar_width, Some(26));
        assert_eq!(restored.sidebar_section_split, Some(0.5));
    }

    #[test]
    fn round_trip_layout_snapshot() {
        let layout = LayoutSnapshot::Split {
            direction: DirectionSnapshot::Horizontal,
            ratio: 0.6,
            first: Box::new(LayoutSnapshot::Pane(0)),
            second: Box::new(LayoutSnapshot::Split {
                direction: DirectionSnapshot::Vertical,
                ratio: 0.5,
                first: Box::new(LayoutSnapshot::Pane(1)),
                second: Box::new(LayoutSnapshot::Pane(2)),
            }),
        };
        let json = serde_json::to_string(&layout).unwrap();
        let restored: LayoutSnapshot = serde_json::from_str(&json).unwrap();

        match restored {
            LayoutSnapshot::Split { ratio, .. } => assert!((ratio - 0.6).abs() < 0.01),
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn round_trip_full_workspace_snapshot() {
        let mut panes = HashMap::new();
        panes.insert(
            0,
            PaneSnapshot {
                cwd: PathBuf::from("/home/can/Projects/herdr"),
                label: None,
                agent_name: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                agent_launch: None,
                launch_argv: None,
                todos: Vec::new(),
                next_todo_id: 1,
                last_input_at_ms: None,
                last_human_input_at_ms: None,
                agent_state_change: None,
                pin_order: None,
                former_public_ids: Vec::new(),
                pane_key: None,
                run_id: None,
                core_terminal: None,
                core_machine_terminal: None,
                suspension: None,
            },
        );
        panes.insert(
            1,
            PaneSnapshot {
                cwd: PathBuf::from("/home/can/Projects/website"),
                label: Some("website".into()),
                agent_name: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                agent_launch: None,
                launch_argv: None,
                todos: Vec::new(),
                next_todo_id: 1,
                last_input_at_ms: None,
                last_human_input_at_ms: None,
                agent_state_change: None,
                pin_order: None,
                former_public_ids: Vec::new(),
                pane_key: None,
                run_id: None,
                core_terminal: None,
                core_machine_terminal: None,
                suspension: None,
            },
        );

        let snap = SessionSnapshot {
            workspaces: vec![WorkspaceSnapshot {
                id: Some("wproj".to_string()),
                custom_name: Some("pi-mono".to_string()),
                identity_cwd: PathBuf::from("/home/can/Projects/herdr"),
                worktree_space: None,
                pin_order: None,
                appearance: None,
                public_pane_numbers: HashMap::from([(0, 1), (1, 2)]),
                next_public_pane_number: 3,
                public_tab_numbers: vec![1],
                next_public_tab_number: 2,
                tabs: vec![TabSnapshot {
                    custom_name: Some("api".to_string()),
                    layout: LayoutSnapshot::Split {
                        direction: DirectionSnapshot::Horizontal,
                        ratio: 0.5,
                        first: Box::new(LayoutSnapshot::Pane(0)),
                        second: Box::new(LayoutSnapshot::Pane(1)),
                    },
                    panes,
                    zoomed: false,
                    focused: Some(0),
                    root_pane: Some(0),
                }],
                active_tab: 0,
            }],
            active: Some(0),
            selected: 0,
            sidebar_width: Some(26),
            sidebar_section_split: Some(0.5),
            collapsed_space_keys: std::collections::HashSet::new(),
            last_client_size: None,
            version: SNAPSHOT_VERSION,
        };

        let json = serde_json::to_string_pretty(&snap).unwrap();
        let restored = parse_snapshot(&json).unwrap();

        assert_eq!(restored.workspaces.len(), 1);
        assert_eq!(restored.workspaces[0].id.as_deref(), Some("wproj"));
        assert_eq!(
            restored.workspaces[0].custom_name.as_deref(),
            Some("pi-mono")
        );
        assert_eq!(restored.workspaces[0].tabs.len(), 1);
        assert_eq!(restored.workspaces[0].tabs[0].panes.len(), 2);
        assert_eq!(
            restored.workspaces[0].tabs[0].panes[&0].cwd,
            PathBuf::from("/home/can/Projects/herdr")
        );
        assert_eq!(
            restored.workspaces[0].tabs[0].panes[&1].label.as_deref(),
            Some("website")
        );
        assert_eq!(restored.sidebar_width, Some(26));
        assert_eq!(restored.sidebar_section_split, Some(0.5));
    }

    #[test]
    fn current_session_fixture_parses() {
        let snap = parse_snapshot(session_fixture("current-herdr")).unwrap();

        assert_eq!(snap.version, 3);
        assert_eq!(snap.workspaces.len(), 2);
        assert_eq!(snap.active, Some(0));
        assert_eq!(snap.selected, 0);
        assert_eq!(snap.sidebar_width, None);
        assert_eq!(snap.sidebar_section_split, None);
        assert_eq!(snap.workspaces[0].tabs.len(), 2);
        assert_eq!(
            snap.workspaces[1].identity_cwd,
            PathBuf::from("/home/test/projects/project-b")
        );
    }

    #[test]
    fn current_dev_session_fixture_parses_additive_fields() {
        let snap = parse_snapshot(session_fixture("current-herdr-dev")).unwrap();

        assert_eq!(snap.version, 3);
        assert_eq!(snap.workspaces.len(), 2);
        assert_eq!(snap.sidebar_section_split, Some(0.4));
        assert_eq!(snap.workspaces[0].active_tab, 1);
        assert_eq!(snap.workspaces[1].tabs[0].panes.len(), 2);
    }

    #[test]
    fn old_snapshot_defaults_sidebar_fields() {
        let json = serde_json::json!({
            "version": SNAPSHOT_VERSION,
            "workspaces": [],
            "active": null,
            "selected": 0
        })
        .to_string();

        let restored = parse_snapshot(&json).unwrap();

        assert_eq!(restored.sidebar_width, None);
        assert_eq!(restored.sidebar_section_split, None);
    }

    #[test]
    fn workspace_pin_is_saved_and_an_old_file_without_it_is_not_pinned() {
        let old = serde_json::json!({
            "identity_cwd": "/tmp/a",
            "tabs": [],
            "active_tab": 0
        });
        let restored: WorkspaceSnapshot = serde_json::from_value(old).unwrap();
        assert_eq!(restored.pin_order, None);

        let pinned = serde_json::json!({
            "identity_cwd": "/tmp/a",
            "tabs": [],
            "active_tab": 0,
            "pin_order": 3
        });
        let restored: WorkspaceSnapshot = serde_json::from_value(pinned).unwrap();
        assert_eq!(restored.pin_order, Some(3));
        let saved = serde_json::to_value(&restored).unwrap();
        assert_eq!(saved["pin_order"], 3);

        let mut unpinned = restored;
        unpinned.pin_order = None;
        let saved = serde_json::to_value(&unpinned).unwrap();
        assert!(saved.get("pin_order").is_none());
    }

    #[test]
    fn workspace_appearance_is_saved_and_an_old_file_without_it_has_none() {
        let old = serde_json::json!({
            "identity_cwd": "/tmp/a",
            "tabs": [],
            "active_tab": 0
        });
        let restored: WorkspaceSnapshot = serde_json::from_value(old).unwrap();
        assert_eq!(restored.appearance, None);
        let saved = serde_json::to_value(&restored).unwrap();
        assert!(saved.get("appearance").is_none(), "unset writes nothing");

        let with = serde_json::json!({
            "identity_cwd": "/tmp/a",
            "tabs": [],
            "active_tab": 0,
            "appearance": { "glyph": "\u{f489}", "color": "Mauve" }
        });
        let restored: WorkspaceSnapshot = serde_json::from_value(with).unwrap();
        assert_eq!(
            restored.appearance,
            Some(crate::workspace::SpaceAppearance {
                glyph: Some("\u{f489}".into()),
                color: Some("Mauve".into()),
            })
        );
        let saved = serde_json::to_value(&restored).unwrap();
        assert_eq!(
            saved["appearance"],
            serde_json::json!({ "glyph": "\u{f489}", "color": "Mauve" })
        );

        let colour_only: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "identity_cwd": "/tmp/a",
            "tabs": [],
            "appearance": { "color": "teal" }
        }))
        .unwrap();
        let saved = serde_json::to_value(&colour_only).unwrap();
        assert_eq!(saved["appearance"], serde_json::json!({ "color": "teal" }));
    }

    #[test]
    fn captured_workspace_appearance_round_trips_and_unset_writes_no_key() {
        let mut state = state_with_workspaces(&["one", "two"]);
        state.workspaces[0].set_appearance(Some(crate::workspace::SpaceAppearance {
            glyph: Some("\u{f489}".into()),
            color: Some("mauve".into()),
        }));

        let json = serde_json::to_string(&capture_from_state(&state)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(value["workspaces"][1].get("appearance").is_none());
        let restored = parse_snapshot(&json).unwrap();
        assert_eq!(
            restored.workspaces[0].appearance,
            state.workspaces[0].appearance
        );
        assert_eq!(restored.workspaces[1].appearance, None);
    }

    #[test]
    fn structure_fingerprint_changes_with_appearance() {
        let base = parse_snapshot(include_str!(
            "../../tests/fixtures/session/current-herdr-session.json"
        ))
        .unwrap();
        let expected = structure_fingerprint(&base).unwrap();

        let mut styled = parse_snapshot(&serde_json::to_string(&base).unwrap()).unwrap();
        styled.workspaces[0].appearance = Some(crate::workspace::SpaceAppearance {
            glyph: None,
            color: Some("red".into()),
        });
        let red = structure_fingerprint(&styled).unwrap();
        assert_ne!(red, expected);

        styled.workspaces[0].appearance = Some(crate::workspace::SpaceAppearance {
            glyph: None,
            color: Some("blue".into()),
        });
        assert_ne!(structure_fingerprint(&styled).unwrap(), red);

        styled.workspaces[0].appearance = None;
        assert_eq!(
            structure_fingerprint(&styled).unwrap(),
            expected,
            "an unset appearance keeps the fingerprint it had before the field"
        );
    }

    #[test]
    fn pane_pin_is_saved_and_an_old_pane_without_it_is_not_pinned() {
        let old = serde_json::json!({ "cwd": "/tmp/a" });
        let restored: PaneSnapshot = serde_json::from_value(old).unwrap();
        assert_eq!(restored.pin_order, None);

        let pinned: PaneSnapshot =
            serde_json::from_value(serde_json::json!({ "cwd": "/tmp/a", "pin_order": 2 })).unwrap();
        assert_eq!(pinned.pin_order, Some(2));
        assert_eq!(serde_json::to_value(&pinned).unwrap()["pin_order"], 2);
    }

    #[test]
    fn snapshot_round_trips_last_client_size() {
        let mut state = state_with_workspaces(&["one"]);
        state.last_client_size = Some((310, 56));

        let json = serde_json::to_string(&capture_from_state(&state)).unwrap();
        let restored = parse_snapshot(&json).unwrap();

        assert_eq!(restored.last_client_size, Some((310, 56)));
        assert_eq!(restored.remembered_client_size(), Some((310, 56)));
    }

    #[test]
    fn snapshot_without_last_client_size_loads() {
        let json = serde_json::json!({
            "version": SNAPSHOT_VERSION,
            "workspaces": [],
            "active": null,
            "selected": 0
        })
        .to_string();

        let restored = parse_snapshot(&json).unwrap();

        assert_eq!(restored.remembered_client_size(), None);
        let unset = capture_from_state(&state_with_workspaces(&["one"]));
        assert!(
            !serde_json::to_string(&unset)
                .unwrap()
                .contains("last_client_size"),
            "an unset size is left out of the file"
        );
    }

    #[test]
    fn zero_last_client_size_is_ignored() {
        for stored in [
            serde_json::json!([0, 0]),
            serde_json::json!([310, 0]),
            serde_json::json!([60, 20]),
            serde_json::json!("wide"),
            serde_json::json!([70000, 56]),
        ] {
            let json = serde_json::json!({
                "version": SNAPSHOT_VERSION,
                "workspaces": [],
                "active": null,
                "selected": 0,
                "sidebar_width": 30,
                "last_client_size": stored,
            })
            .to_string();

            let restored = parse_snapshot(&json)
                .unwrap_or_else(|err| panic!("{stored} must not lose the session: {err}"));

            assert_eq!(restored.remembered_client_size(), None, "{stored}");
            assert_eq!(restored.sidebar_width, Some(30), "{stored}");
        }
    }

    #[test]
    fn old_pane_snapshot_with_embedded_history_is_ignored() {
        let json = serde_json::json!({
            "version": SNAPSHOT_VERSION,
            "workspaces": [{
                "id": "wtest",
                "identity_cwd": "/tmp",
                "tabs": [{
                    "layout": { "Pane": 0 },
                    "panes": {
                        "0": {
                            "cwd": "/tmp",
                            "history": {
                                "ansi": "legacy-secret",
                                "lines": 1
                            }
                        }
                    },
                    "zoomed": false,
                    "focused": 0,
                    "root_pane": 0
                }],
                "active_tab": 0
            }],
            "active": 0,
            "selected": 0
        })
        .to_string();

        let restored = parse_snapshot(&json).unwrap();

        let encoded = serde_json::to_string(&restored).unwrap();
        assert!(!encoded.contains("legacy-secret"));
        assert!(!encoded.contains("\"history\""));
    }

    #[test]
    fn legacy_workspace_snapshot_migrates_to_single_tab() {
        let snap = parse_snapshot(session_fixture("legacy-pre-tabs-v2")).unwrap();
        let ws = &snap.workspaces[0];

        assert_eq!(snap.version, 2);
        assert_eq!(snap.workspaces.len(), 1);
        assert_eq!(ws.custom_name.as_deref(), Some("legacy"));
        assert_eq!(ws.identity_cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(ws.active_tab, 0);
        assert_eq!(ws.tabs.len(), 1);
        assert_eq!(ws.tabs[0].focused, Some(1));
        assert_eq!(ws.tabs[0].root_pane, Some(0));
        assert_eq!(ws.tabs[0].panes[&0].cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(ws.tabs[0].panes[&1].cwd, PathBuf::from("/tmp/herdr"));
    }

    #[test]
    fn capture_contract_tracks_workspace_order_active_and_selected() {
        let mut state = state_with_workspaces(&["a", "b", "c"]);
        state.active = Some(1);
        state.selected = 2;

        state.move_workspace(1, 0);

        let snapshot = capture_from_state(&state);
        let ids: Vec<_> = state.workspaces.iter().map(|ws| ws.id.clone()).collect();
        let captured_ids: Vec<_> = snapshot
            .workspaces
            .iter()
            .map(|ws| ws.id.clone().unwrap())
            .collect();
        assert_eq!(captured_ids, ids);
        assert_eq!(snapshot.active, state.active);
        assert_eq!(snapshot.selected, state.selected);
    }

    #[test]
    fn capture_contract_tracks_workspace_and_tab_names_and_active_tab() {
        let mut state = state_with_workspaces(&["one"]);
        state.workspaces[0].set_custom_name("renamed-workspace".into());
        let second_tab = state.workspaces[0].test_add_tab(Some("logs"));
        state.workspaces[0].switch_tab(second_tab);
        state.workspaces[0].tabs[0].set_custom_name("main".into());

        let snapshot = capture_from_state(&state);
        let workspace = &snapshot.workspaces[0];
        assert_eq!(workspace.custom_name.as_deref(), Some("renamed-workspace"));
        assert_eq!(workspace.active_tab, second_tab);
        assert_eq!(workspace.tabs[0].custom_name.as_deref(), Some("main"));
        assert_eq!(workspace.tabs[1].custom_name.as_deref(), Some("logs"));
    }

    #[test]
    fn capture_contract_tracks_workspace_closure() {
        let mut state = state_with_workspaces(&["one", "two"]);
        state.selected = 1;
        state.active = Some(1);

        state.close_selected_workspace();

        let snapshot = capture_from_state(&state);
        assert_eq!(snapshot.workspaces.len(), 1);
        assert_eq!(snapshot.workspaces[0].custom_name.as_deref(), Some("one"));
        assert_eq!(snapshot.active, Some(0));
        assert_eq!(snapshot.selected, 0);
    }

    #[test]
    fn capture_contract_omits_legacy_server_chrome_state() {
        let state = state_with_workspaces(&["one"]);

        let snapshot = capture_from_state(&state);
        assert_eq!(snapshot.sidebar_width, None);
        assert_eq!(snapshot.sidebar_section_split, None);
        assert!(snapshot.collapsed_space_keys.is_empty());
    }

    #[test]
    fn capture_contract_tracks_worktree_space_membership() {
        let mut state = state_with_workspaces(&["main"]);
        state.workspaces[0].worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "repo-key".into(),
            label: "herdr".into(),
            repo_root: PathBuf::from("/repo/herdr"),
            checkout_path: PathBuf::from("/repo/herdr/worktree-a"),
            is_linked_worktree: true,
        });

        let snapshot = capture_from_state(&state);

        assert_eq!(
            snapshot.workspaces[0].worktree_space,
            state.workspaces[0].worktree_space
        );
    }

    #[test]
    fn capture_contract_tracks_layout_focus_zoom_and_root_pane() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        state.workspaces[0].tabs[0].layout.focus_pane(second);
        state.toggle_zoom();

        let snapshot = capture_from_state(&state);
        let tab = &snapshot.workspaces[0].tabs[0];
        assert!(matches!(tab.layout, LayoutSnapshot::Split { .. }));
        assert_eq!(tab.focused, Some(second.raw()));
        assert_eq!(tab.root_pane, Some(root.raw()));
        assert!(tab.zoomed);
        assert_eq!(tab.panes.len(), 2);
    }

    #[test]
    fn capture_contract_tracks_focus_navigation() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        crate::ui::compute_view_with_runtime_registry(
            &mut state,
            &crate::terminal::TerminalRuntimeRegistry::new(),
            Rect::new(0, 0, 106, 20),
        );

        state.navigate_pane(NavDirection::Right);

        let snapshot = capture_from_state(&state);
        assert_eq!(snapshot.workspaces[0].tabs[0].focused, Some(second.raw()));
        assert_ne!(snapshot.workspaces[0].tabs[0].focused, Some(root.raw()));
    }

    #[test]
    fn capture_contract_tracks_resize_ratio_changes() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        state.workspaces[0].test_split(Direction::Horizontal);
        state.workspaces[0].layout.focus_pane(root);
        crate::ui::compute_view_with_runtime_registry(
            &mut state,
            &crate::terminal::TerminalRuntimeRegistry::new(),
            Rect::new(0, 0, 106, 20),
        );
        let before = capture_from_state(&state);

        state.resize_pane(NavDirection::Right);

        let after = capture_from_state(&state);
        let before_ratio = root_split_ratio(&before.workspaces[0].tabs[0]).unwrap();
        let after_ratio = root_split_ratio(&after.workspaces[0].tabs[0]).unwrap();
        assert_ne!(before_ratio, after_ratio);
    }

    #[test]
    fn capture_contract_tracks_tab_closure() {
        let mut state = state_with_workspaces(&["one"]);
        let second_tab = state.workspaces[0].test_add_tab(Some("logs"));
        state.switch_tab(second_tab);

        state.close_tab();

        let snapshot = capture_from_state(&state);
        let workspace = &snapshot.workspaces[0];
        assert_eq!(workspace.tabs.len(), 1);
        assert_eq!(workspace.active_tab, 0);
        assert!(workspace.tabs[0].custom_name.is_none());
    }

    #[test]
    fn capture_contract_tracks_pane_closure() {
        let mut state = state_with_workspaces(&["one"]);
        state.workspaces[0].test_split(Direction::Horizontal);

        state.close_pane();

        let snapshot = capture_from_state(&state);
        let tab = &snapshot.workspaces[0].tabs[0];
        assert_eq!(tab.panes.len(), 1);
        assert!(matches!(tab.layout, LayoutSnapshot::Pane(_)));
        assert!(!tab.zoomed);
    }

    #[test]
    fn capture_contract_tracks_public_id_counters() {
        let mut state = state_with_workspaces(&["one"]);
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        let third = state.workspaces[0].test_split(Direction::Vertical);
        let second_tab = state.workspaces[0].test_add_tab(None);

        state.workspaces[0].close_pane(second);

        let snapshot = capture_from_state(&state);
        let workspace = &snapshot.workspaces[0];
        assert_eq!(
            workspace.public_pane_numbers,
            HashMap::from([
                (state.workspaces[0].tabs[0].root_pane.raw(), 1),
                (third.raw(), 3),
                (state.workspaces[0].tabs[second_tab].root_pane.raw(), 4),
            ])
        );
        assert_eq!(workspace.next_public_pane_number, 5);
        assert_eq!(workspace.public_tab_numbers, vec![1, 2]);
        assert_eq!(workspace.next_public_tab_number, 3);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn capture_prefers_live_shell_cwd_and_keeps_it_after_exit() {
        let old = std::env::current_dir().unwrap();
        let new = std::env::temp_dir().join(format!(
            "herdr-persist-cwd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&new).unwrap();
        let new = std::fs::canonicalize(new).unwrap();
        let mut state = AppState::test_new();
        state.workspaces = vec![Workspace::test_new("cwd-source")];
        state.workspaces[0].identity_cwd = old.clone();
        state.active = Some(0);
        state.ensure_test_terminals();
        let pane_id = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].terminal_id(pane_id).unwrap().clone();
        let (events, _rx) = tokio::sync::mpsc::channel(32);
        let runtime = crate::terminal::TerminalRuntime::spawn(
            pane_id,
            24,
            80,
            old.clone(),
            0,
            Default::default(),
            None,
            crate::pane::PaneShellConfig::new("/bin/sh", crate::config::ShellModeConfig::NonLogin),
            &crate::pane::PaneLaunchEnv::default(),
            crate::pane::RuntimeChoice::Preferred,
            events,
            std::sync::Arc::new(tokio::sync::Notify::new()),
            std::sync::Arc::new(crate::render_signal::RenderSignal::new()),
        )
        .unwrap();
        let pid = runtime.child_pid().unwrap();
        runtime
            .try_send_bytes(bytes::Bytes::from(format!(
                "cd '{}'; printf '\\033]7;file://{}\\007'; exec sleep 30\n",
                new.display(),
                old.display()
            )))
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while (crate::platform::process_cwd(pid).as_ref() != Some(&new)
            || runtime.cwd().as_ref() != Some(&old))
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(crate::platform::process_cwd(pid), Some(new.clone()));
        assert_eq!(
            runtime.cwd(),
            Some(old.clone()),
            "existing reported-cwd accessor is unchanged"
        );
        let mut runtimes = TerminalRuntimeRegistry::new();
        runtimes.insert(terminal_id, runtime);
        let before = capture_from_state_with_runtimes(&state, &runtimes);
        assert_eq!(
            before.workspaces[0].tabs[0]
                .panes
                .values()
                .next()
                .unwrap()
                .cwd,
            new
        );
        assert_eq!(before.workspaces[0].identity_cwd, new);
        assert_eq!(runtimes.values().next().unwrap().cwd(), Some(old.clone()));
        crate::platform::signal_processes(&[pid], crate::platform::Signal::Kill);
        let exit_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while crate::platform::process_cwd(pid).is_some()
            && std::time::Instant::now() < exit_deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(crate::platform::process_cwd(pid).is_none());
        let after = capture_from_state_with_runtimes(&state, &runtimes);
        assert_eq!(
            after.workspaces[0].tabs[0]
                .panes
                .values()
                .next()
                .unwrap()
                .cwd,
            new
        );
        assert_eq!(after.workspaces[0].identity_cwd, new);
        assert_eq!(runtimes.values().next().unwrap().cwd(), Some(old));
        for (_, runtime) in runtimes.drain() {
            runtime.shutdown();
        }
        std::fs::remove_dir(new).unwrap();
    }

    #[test]
    fn capture_contract_tracks_workspace_identity_and_pane_cwds() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        state.workspaces[0].identity_cwd = PathBuf::from("/tmp/pion");
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        state.ensure_test_terminals();
        let root_terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        state.terminals.get_mut(&root_terminal_id).unwrap().cwd = PathBuf::from("/tmp/pion");
        let second_terminal_id = state.workspaces[0].tabs[0].panes[&second]
            .attached_terminal_id
            .clone();
        state.terminals.get_mut(&second_terminal_id).unwrap().cwd = PathBuf::from("/tmp/herdr");

        let snapshot = capture_from_state(&state);
        let workspace = &snapshot.workspaces[0];
        let tab = &workspace.tabs[0];
        assert_eq!(workspace.identity_cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(tab.panes[&root.raw()].cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(tab.panes[&second.raw()].cwd, PathBuf::from("/tmp/herdr"));
    }

    #[tokio::test]
    async fn capture_contract_tracks_pane_history_from_runtime() {
        let state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let mut terminal_runtimes = TerminalRuntimeRegistry::new();
        terminal_runtimes.insert(
            terminal_id,
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(
                20,
                3,
                4096,
                b"alpha\r\nbeta\r\ngamma\r\n",
            ),
        );

        let snapshot = capture_from_state_with_runtimes(&state, &terminal_runtimes);
        let encoded = serde_json::to_string(&snapshot).unwrap();
        assert!(!encoded.contains("alpha"));
        assert!(!encoded.contains("\"history\""));

        let history_snapshot = capture_history_from_state_with_runtimes(&state, &terminal_runtimes);
        let history = &history_snapshot.workspaces[0].tabs[0].panes[&root.raw()];

        assert!(history.ansi.contains("alpha"));
        assert!(history.ansi.contains("gamma"));
        assert!(history.lines >= 3);
    }

    // V7 (core-phase3 D6): a pane reattached in a core session other than
    // the primary saves that session, so the next restore looks there.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pane_reattached_in_another_core_session_saves_that_session() {
        let runtime_dir = PathBuf::from(format!("/tmp/hcv7-{}", std::process::id()));
        std::env::set_var("XDG_RUNTIME_DIR", &runtime_dir);
        let primary = crate::pane::FakeCore::start();
        std::env::set_var("HC_SOCKET", &primary.socket);
        let legacy =
            crate::pane::FakeCore::start_in(runtime_dir.join("herdr-core"), "herdr.sock", |_| {});
        legacy.add_terminal(serde_json::json!({"address": "t7", "state": "live",
            "labels": {"herdr.session": crate::pane::herdr_session_label(), "herdr.pane_id": "w1-p1"}}));
        let state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let (events, _rx) = tokio::sync::mpsc::channel(64);
        let runtime = crate::terminal::TerminalRuntime::reattach_core(
            root,
            24,
            80,
            crate::pane::CoreTerminalLink {
                agent: None,
                session: "herdr".into(),
                address: "t7".into(),
                program: None,
                launch: None,
                far_pid: None,
                machine_cwd: None,
            },
            Some("w1-p1".into()),
            0,
            crate::terminal_theme::TerminalTheme::default(),
            None,
            events,
            std::sync::Arc::new(tokio::sync::Notify::new()),
            std::sync::Arc::new(crate::render_signal::RenderSignal::new()),
        )
        .expect("attached in session herdr");
        let mut terminal_runtimes = TerminalRuntimeRegistry::new();
        terminal_runtimes.insert(terminal_id, runtime);

        let snapshot = capture_from_state_with_runtimes(&state, &terminal_runtimes);
        let saved = serde_json::to_value(&snapshot.workspaces[0].tabs[0].panes[&root.raw()])
            .expect("pane json");
        assert_eq!(saved["core_terminal"]["session"], "herdr", "{saved}");
        assert_eq!(saved["core_terminal"]["address"], "t7", "{saved}");
        assert!(
            !primary
                .methods()
                .iter()
                .any(|method| method.starts_with("terminal.")),
            "the primary was not asked: {:?}",
            primary.methods()
        );
        for (_, runtime) in terminal_runtimes.drain() {
            runtime.shutdown();
        }
        let _ = std::fs::remove_dir_all(runtime_dir);
    }

    #[tokio::test]
    async fn capture_contract_tracks_history_for_each_pane() {
        let mut state = state_with_workspaces(&["one"]);
        let first = state.workspaces[0].tabs[0].root_pane;
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        let first_terminal_id = state.workspaces[0].tabs[0].panes[&first]
            .attached_terminal_id
            .clone();
        let second_terminal_id = state.workspaces[0].tabs[0].panes[&second]
            .attached_terminal_id
            .clone();
        let mut terminal_runtimes = TerminalRuntimeRegistry::new();
        terminal_runtimes.insert(
            first_terminal_id,
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(
                20,
                3,
                4096,
                b"first-pane-history\r\n",
            ),
        );
        terminal_runtimes.insert(
            second_terminal_id,
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(
                20,
                3,
                4096,
                b"second-pane-history\r\n",
            ),
        );

        let snapshot = capture_from_state_with_runtimes(&state, &terminal_runtimes);
        let encoded = serde_json::to_string(&snapshot).unwrap();
        assert!(!encoded.contains("first-pane-history"));
        assert!(!encoded.contains("second-pane-history"));

        let history_snapshot = capture_history_from_state_with_runtimes(&state, &terminal_runtimes);
        let tab = &history_snapshot.workspaces[0].tabs[0];
        let first_history = &tab.panes[&first.raw()];
        let second_history = &tab.panes[&second.raw()];

        assert!(first_history.ansi.contains("first-pane-history"));
        assert!(second_history.ansi.contains("second-pane-history"));
    }

    #[test]
    fn capture_contract_tracks_hook_authority_agent_session() {
        let mut state = state_with_workspaces(&["one"]);
        let session_path = test_session_path("pi-session.jsonl");
        let root = state.workspaces[0].tabs[0].root_pane;
        state.ensure_test_terminals();
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let terminal = state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_detected_state(
            Some(crate::detect::Agent::Pi),
            crate::detect::AgentState::Idle,
        );
        terminal.set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
            source: "herdr:pi".into(),
            agent: "pi".into(),
            session_ref: crate::agent_resume::AgentSessionRef::path(session_path.clone()).unwrap(),
        });
        terminal.set_hook_authority_with_session_ref(
            "herdr:pi".into(),
            "pi".into(),
            crate::detect::AgentState::Working,
            None,
            crate::agent_resume::AgentSessionRef::path(session_path.clone()),
            Some(20),
        );

        let snapshot = capture_from_state(&state);
        let agent_session = snapshot.workspaces[0].tabs[0].panes[&root.raw()]
            .agent_session
            .as_ref()
            .expect("agent session should be captured");

        assert_eq!(agent_session.source, "herdr:pi");
        assert_eq!(agent_session.agent, "pi");
        assert_eq!(
            agent_session.kind,
            crate::agent_resume::AgentSessionRefKind::Path
        );
        assert_eq!(agent_session.value, session_path);
    }

    #[test]
    fn capture_contract_includes_reported_agent_resume() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        state.ensure_test_terminals();
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let terminal = state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_hook_authority(
            "prime-agent".into(),
            "prime-agent".into(),
            crate::detect::AgentState::Idle,
            None,
            Some(1),
        );
        assert!(terminal.record_reported_resume(
            "prime-agent",
            "prime-agent",
            Some(1),
            vec!["prime-agent".into(), "--resume".into(), "a".into()],
        ));

        let snapshot = capture_from_state(&state);
        let resume = snapshot.workspaces[0].tabs[0].panes[&root.raw()]
            .agent_resume
            .as_ref()
            .expect("reported resume should be captured");

        assert_eq!(resume.source, "prime-agent");
        assert_eq!(resume.agent, "prime-agent");
        assert_eq!(resume.argv, vec!["prime-agent", "--resume", "a"]);
    }

    /// Fork issue 248: the carried environment is saved, and a file written
    /// before it existed still loads.
    #[test]
    fn agent_launch_env_round_trips_and_older_files_load() {
        let launch = PaneAgentLaunchSnapshot {
            agent: "claude".into(),
            flags: Vec::new(),
            started_at_ms: None,
            env: vec!["CLAUDE_CONFIG_DIR=/u/.claude-b".into()],
        };
        let json = serde_json::to_value(&launch).unwrap();
        assert_eq!(json["env"][0], "CLAUDE_CONFIG_DIR=/u/.claude-b");
        assert_eq!(
            serde_json::from_value::<PaneAgentLaunchSnapshot>(json).unwrap(),
            launch
        );
        let older: PaneAgentLaunchSnapshot =
            serde_json::from_value(serde_json::json!({"agent": "claude", "flags": []})).unwrap();
        assert!(older.env.is_empty());
        let none = PaneAgentLaunchSnapshot {
            env: Vec::new(),
            ..launch
        };
        assert!(serde_json::to_value(none).unwrap().get("env").is_none());
    }

    #[test]
    fn capture_contract_includes_agent_launch_flags() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        state.ensure_test_terminals();
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let terminal = state.terminals.get_mut(&terminal_id).unwrap();
        terminal
            .set_detected_agent_process_at(crate::detect::Agent::Claude, std::time::Instant::now());
        terminal.record_agent_launch(
            crate::detect::Agent::Claude,
            Some(&crate::agent_resume::AgentLaunchArgv {
                argv: ["claude", "--settings", "/u/gpt.json", "hello"]
                    .map(String::from)
                    .to_vec(),
                cwd: None,
                started_at_ms: None,
                env: Vec::new(),
            }),
        );

        let snapshot = capture_from_state(&state);
        let pane = &snapshot.workspaces[0].tabs[0].panes[&root.raw()];

        assert_eq!(
            pane.agent_launch,
            Some(PaneAgentLaunchSnapshot {
                agent: "claude".into(),
                flags: vec!["--settings".into(), "/u/gpt.json".into()],
                started_at_ms: None,
                env: Vec::new(),
            })
        );
        let json = serde_json::to_value(pane).unwrap();
        assert_eq!(
            json["agent_launch"],
            serde_json::json!({"agent": "claude", "flags": ["--settings", "/u/gpt.json"]})
        );
        let mut older = json;
        older.as_object_mut().unwrap().remove("agent_launch");
        let loaded: PaneSnapshot = serde_json::from_value(older).unwrap();
        assert_eq!(
            loaded.agent_launch, None,
            "files written before the field still load"
        );
    }

    #[test]
    fn capture_contract_preserves_restored_agent_session() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        state.ensure_test_terminals();
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
                source: "herdr:opencode".into(),
                agent: "opencode".into(),
                session_ref: crate::agent_resume::AgentSessionRef::id("opencode-session").unwrap(),
            });

        let snapshot = capture_from_state(&state);
        let agent_session = snapshot.workspaces[0].tabs[0].panes[&root.raw()]
            .agent_session
            .as_ref()
            .expect("persisted agent session should be captured");

        assert_eq!(agent_session.source, "herdr:opencode");
        assert_eq!(agent_session.agent, "opencode");
        assert_eq!(
            agent_session.kind,
            crate::agent_resume::AgentSessionRefKind::Id
        );
        assert_eq!(agent_session.value, "opencode-session");
    }

    #[test]
    fn old_unversioned_snapshot_loads_as_version_0() {
        let json = r#"{"workspaces":[],"active":null,"selected":0}"#;
        let snap = parse_snapshot(json).unwrap();
        assert_eq!(snap.version, 0);
    }

    #[test]
    fn future_version_is_rejected() {
        let json = r#"{"version":999,"workspaces":[],"active":null,"selected":0}"#;
        assert!(parse_snapshot(json).is_err());
    }

    #[test]
    fn active_tab_default_is_zero() {
        let json = r#"{"custom_name":"test","identity_cwd":"/tmp","tabs":[]}"#;
        let ws: WorkspaceSnapshot = serde_json::from_str(json).unwrap();
        assert_eq!(ws.active_tab, 0);
    }

    #[test]
    fn pane_snapshot_round_trips_todos() {
        let snapshot = PaneSnapshot {
            agent_resume: None,
            agent_launch: None,
            cwd: std::path::PathBuf::from("/tmp"),
            label: None,
            agent_name: None,
            managed_agent_kind: None,
            agent_session: None,
            launch_argv: None,
            todos: vec![PaneTodoSnapshot {
                id: 3,
                text: "rerun the deploy".into(),
                done: false,
                priority: crate::terminal::todo::TodoPriority::High,
                link_pane: Some(11),
                link_label: Some("infra".into()),
                created_at_unix: 100,
                updated_at_unix: 200,
                migrated_to: Some("ac.tk-m-abc".into()),
            }],
            next_todo_id: 4,
            last_input_at_ms: None,
            last_human_input_at_ms: None,
            agent_state_change: None,
            pin_order: None,
            former_public_ids: Vec::new(),
            pane_key: None,
            run_id: None,
            core_terminal: None,
            core_machine_terminal: None,
            suspension: None,
        };

        let json = serde_json::to_string(&snapshot).unwrap();
        let back: PaneSnapshot = serde_json::from_str(&json).unwrap();

        assert_eq!(back.todos.len(), 1);
        assert_eq!(back.todos[0].id, 3);
        assert_eq!(back.todos[0].text, "rerun the deploy");
        assert_eq!(
            back.todos[0].priority,
            crate::terminal::todo::TodoPriority::High
        );
        assert_eq!(back.todos[0].link_pane, Some(11));
        assert_eq!(back.todos[0].link_label.as_deref(), Some("infra"));
        assert_eq!(back.todos[0].migrated_to.as_deref(), Some("ac.tk-m-abc"));
        assert_eq!(back.next_todo_id, 4);
    }

    // core-phase5 D5: a `core_machine_terminal` whose address names no
    // machine is no link: never taken for a terminal of this Mac.
    #[cfg(unix)]
    #[test]
    fn a_machine_link_without_a_machine_is_no_link() {
        let pane: PaneSnapshot = serde_json::from_value(serde_json::json!({
            "cwd": MACHINE_PANE_CWD,
            "core_machine_terminal": {"session": "herdr", "address": "t3", "machine_cwd": "/tmp"}
        }))
        .unwrap();
        assert_eq!(pane.core_link(), None);
        assert_eq!(pane.local_cwd(), None, "a folder no host has");
        let pane: PaneSnapshot = serde_json::from_value(serde_json::json!({
            "cwd": MACHINE_PANE_CWD,
            "core_machine_terminal": {"session": "herdr", "address": "loop/t3", "machine_cwd": "/tmp"}
        }))
        .unwrap();
        assert_eq!(
            pane.core_link().map(|link| link.address.as_str()),
            Some("loop/t3")
        );
        assert_eq!(pane.local_cwd(), None, "its folder is the machine's");
        assert_eq!(
            pane.core_link().and_then(|saved| saved.link().machine_cwd),
            Some(std::path::PathBuf::from("/tmp"))
        );
    }

    // Security review M1 and M6: a machine's folder is never a folder of
    // this Mac, whatever the save says. A local link with a `machine_cwd`
    // (a malformed or migrated save) restores in its own `cwd`, and with
    // the `cwd` no host has, in none.
    #[cfg(unix)]
    #[test]
    fn a_machine_folder_is_never_a_local_one() {
        let here = std::env::temp_dir();
        for (cwd, expected) in [
            (here.clone(), Some(here.as_path())),
            (std::path::PathBuf::from(MACHINE_PANE_CWD), None),
        ] {
            let pane: PaneSnapshot = serde_json::from_value(serde_json::json!({
                "cwd": cwd,
                "core_terminal": {"session": "herdr", "address": "t3", "machine_cwd": "/far"}
            }))
            .unwrap();
            assert_eq!(pane.local_cwd(), expected, "{cwd:?}");
        }
    }

    // Third read, finding 3: a build before machine panes saved, then gave
    // back, the pane `cwd` no host has without the machine's folder. It is
    // no folder at all: not a local one, and never saved as the folder on
    // the machine.
    #[cfg(unix)]
    #[test]
    fn the_machine_pane_cwd_is_never_a_folder() {
        let pane: PaneSnapshot = serde_json::from_value(serde_json::json!({
            "cwd": MACHINE_PANE_CWD,
            "core_terminal": {"session": "herdr", "address": "loop/t3"}
        }))
        .unwrap();
        assert_eq!(pane.local_cwd(), None);
        let mut link = pane.core_link().expect("link").link();
        assert_eq!(link.machine_cwd, None, "unknown");
        link.machine_cwd = Some(MACHINE_PANE_CWD.into());
        let saved = PaneCoreTerminalSnapshot::on_machine(link);
        assert_eq!(
            saved.machine_cwd, None,
            "never saved as the machine's folder"
        );
        let pane: PaneSnapshot = serde_json::from_value(serde_json::json!({
            "cwd": MACHINE_PANE_CWD,
            "core_machine_terminal": {"session": "herdr", "address": "loop/t3",
                                      "machine_cwd": MACHINE_PANE_CWD}
        }))
        .unwrap();
        assert_eq!(
            pane.core_link().and_then(|saved| saved.link().machine_cwd),
            None
        );
    }

    #[test]
    fn a_core_panes_terminal_round_trips_and_older_files_load_without_it() {
        // core-backend D10: the link the next server attaches by.
        let json = r#"{"cwd":"/tmp","core_terminal":{"session":"herdr","address":"t7"}}"#;
        let pane: PaneSnapshot = serde_json::from_str(json).unwrap();
        assert_eq!(
            pane.core_terminal,
            Some(PaneCoreTerminalSnapshot {
                session: "herdr".into(),
                address: "t7".into(),
                pid: None,
                pid_started: None,
                agent_pid: None,
                agent_pid_started: None,
                machine_cwd: None,
                launch: None,
                far_pid: None,
            })
        );
        let back = serde_json::to_value(&pane).unwrap();
        assert_eq!(back["core_terminal"]["address"], "t7");

        // A file from before the field, and every PTY pane, has none and
        // writes none.
        let old: PaneSnapshot = serde_json::from_str(r#"{"cwd":"/tmp"}"#).unwrap();
        assert_eq!(old.core_terminal, None);
        let written = serde_json::to_value(&old).unwrap();
        assert!(written.get("core_terminal").is_none(), "{written}");
    }

    // Fork issue 320: a save keeps the run a pane attached to, so a restore
    // attaches only to it: this Mac's pane its launch label (beside its pid),
    // a machine's pane its launch and the machine's pid, which goes nowhere
    // a pid of this Mac is read. A save from before has neither.
    #[test]
    fn a_core_link_keeps_the_run_it_attached_to() {
        let local = crate::pane::CoreTerminalLink {
            session: "herdr".into(),
            address: "t7".into(),
            program: Some(crate::platform::ProgramIdentity {
                pid: 4242,
                started: 99,
            }),
            launch: Some("L1".into()),
            ..Default::default()
        };
        let saved =
            serde_json::to_value(PaneCoreTerminalSnapshot::from_link(local.clone())).unwrap();
        assert_eq!(saved["launch"], "L1");
        assert!(saved.get("far_pid").is_none(), "{saved}");
        let back: PaneCoreTerminalSnapshot = serde_json::from_value(saved).unwrap();
        assert_eq!(back.link(), local);

        let far = crate::pane::CoreTerminalLink {
            session: "herdr".into(),
            address: "loop/t3".into(),
            launch: Some("L2".into()),
            far_pid: Some(777),
            ..Default::default()
        };
        let saved =
            serde_json::to_value(PaneCoreTerminalSnapshot::on_machine(far.clone())).unwrap();
        assert_eq!(saved["far_pid"], 777);
        assert!(saved.get("pid").is_none(), "no pid of this Mac: {saved}");
        let back: PaneCoreTerminalSnapshot = serde_json::from_value(saved).unwrap();
        assert_eq!(back.link(), far);
        assert_eq!(back.link().program, None);

        let older: PaneCoreTerminalSnapshot =
            serde_json::from_str(r#"{"session":"herdr","address":"loop/t3","launch":"L2"}"#)
                .unwrap();
        assert_eq!(older.link().far_pid, None);
    }

    // V31 (core-phase3 D1b): the link's pid fields are optional both ways.
    #[test]
    fn a_core_link_records_its_program_and_phase_2_links_still_load() {
        let phase2: PaneCoreTerminalSnapshot =
            serde_json::from_str(r#"{"session":"herdr","address":"t7"}"#).unwrap();
        assert_eq!((phase2.pid, phase2.pid_started), (None, None));
        assert_eq!(phase2.link().program, None);
        let written = serde_json::to_value(&phase2).unwrap();
        assert!(written.get("pid").is_none(), "{written}");
        assert!(written.get("pid_started").is_none(), "{written}");

        let link = crate::pane::CoreTerminalLink {
            session: "herdr".into(),
            address: "t7".into(),
            program: Some(crate::platform::ProgramIdentity {
                pid: 4242,
                started: 99,
            }),
            // Security review M3: the agent survives a save as well.
            agent: Some(crate::platform::ProgramIdentity {
                pid: 4343,
                started: 98,
            }),
            launch: None,
            far_pid: None,
            machine_cwd: None,
        };
        let saved = PaneCoreTerminalSnapshot::from_link(link.clone());
        let json = serde_json::to_string(&saved).unwrap();
        assert_eq!(
            serde_json::from_str::<PaneCoreTerminalSnapshot>(&json)
                .unwrap()
                .link(),
            link
        );

        // A phase 2 build reads a phase 3 link and drops the new fields.
        #[derive(serde::Deserialize, Debug, PartialEq)]
        struct Phase2Link {
            session: String,
            address: String,
        }
        assert_eq!(
            serde_json::from_str::<Phase2Link>(&json).unwrap(),
            Phase2Link {
                session: "herdr".into(),
                address: "t7".into()
            }
        );

        // A pid of 0 is no identity.
        let zero: PaneCoreTerminalSnapshot =
            serde_json::from_str(r#"{"session":"herdr","address":"t7","pid":0,"pid_started":5}"#)
                .unwrap();
        assert_eq!(zero.link().program, None);
    }

    #[test]
    fn pane_snapshot_without_todos_omits_the_field() {
        let snapshot = PaneSnapshot {
            agent_resume: None,
            agent_launch: None,
            cwd: std::path::PathBuf::from("/tmp"),
            label: None,
            agent_name: None,
            managed_agent_kind: None,
            agent_session: None,
            launch_argv: None,
            todos: Vec::new(),
            next_todo_id: 1,
            last_input_at_ms: None,
            last_human_input_at_ms: None,
            agent_state_change: None,
            pin_order: None,
            former_public_ids: Vec::new(),
            pane_key: None,
            run_id: None,
            core_terminal: None,
            core_machine_terminal: None,
            suspension: None,
        };

        let json = serde_json::to_string(&snapshot).unwrap();

        assert!(
            !json.contains("todos"),
            "todo-free panes must serialize as before: {json}"
        );
        assert!(
            !json.contains("next_todo_id"),
            "todo-free panes must serialize as before: {json}"
        );
    }

    #[test]
    fn pane_snapshot_loads_session_files_written_before_todos_existed() {
        let json = r#"{"cwd":"/tmp"}"#;

        let snapshot: PaneSnapshot = serde_json::from_str(json).unwrap();

        assert!(snapshot.todos.is_empty());
        assert_eq!(snapshot.next_todo_id, 1, "counter must default to 1, not 0");
    }

    #[test]
    fn capture_contract_tracks_pane_todos_and_link_targets() {
        let mut state = state_with_workspaces(&["todos"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        state.ensure_test_terminals();
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let terminal = state.terminals.get_mut(&terminal_id).unwrap();
        terminal
            .add_todo(
                "rerun the deploy",
                crate::terminal::todo::TodoPriority::High,
                Some(crate::terminal::todo::TodoLink {
                    pane: Some(second),
                    label: "infra".into(),
                }),
                100,
            )
            .unwrap();
        terminal
            .add_todo("plain", crate::terminal::todo::TodoPriority::Low, None, 101)
            .unwrap();

        let snapshot = capture_from_state(&state);
        let pane = &snapshot.workspaces[0].tabs[0].panes[&root.raw()];

        assert_eq!(pane.todos.len(), 2);
        assert_eq!(pane.todos[0].text, "rerun the deploy");
        assert_eq!(
            pane.todos[0].priority,
            crate::terminal::todo::TodoPriority::High
        );
        assert_eq!(pane.todos[0].link_pane, Some(second.raw()));
        assert_eq!(pane.todos[0].link_label.as_deref(), Some("infra"));
        assert_eq!(pane.todos[1].link_pane, None);
        assert_eq!(pane.todos[1].link_label, None);
        assert_eq!(pane.next_todo_id, 3);
        assert!(
            snapshot.workspaces[0].tabs[0].panes[&second.raw()]
                .todos
                .is_empty(),
            "todos belong to the pane that owns them"
        );
    }

    #[test]
    fn snapshot_parsing_preserves_missing_cwd() {
        let mut panes = HashMap::new();
        panes.insert(
            0,
            PaneSnapshot {
                cwd: PathBuf::from("/tmp/this-directory-does-not-exist-for-herdr-test"),
                label: None,
                agent_name: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                agent_launch: None,
                launch_argv: None,
                todos: Vec::new(),
                next_todo_id: 1,
                last_input_at_ms: None,
                last_human_input_at_ms: None,
                agent_state_change: None,
                pin_order: None,
                former_public_ids: Vec::new(),
                pane_key: None,
                run_id: None,
                core_terminal: None,
                core_machine_terminal: None,
                suspension: None,
            },
        );
        panes.insert(
            1,
            PaneSnapshot {
                cwd: std::env::var("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| PathBuf::from("/tmp")),
                label: None,
                agent_name: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                agent_launch: None,
                launch_argv: None,
                todos: Vec::new(),
                next_todo_id: 1,
                last_input_at_ms: None,
                last_human_input_at_ms: None,
                agent_state_change: None,
                pin_order: None,
                former_public_ids: Vec::new(),
                pane_key: None,
                run_id: None,
                core_terminal: None,
                core_machine_terminal: None,
                suspension: None,
            },
        );

        let snap = SessionSnapshot {
            version: SNAPSHOT_VERSION,
            workspaces: vec![WorkspaceSnapshot {
                id: Some("test-ws".to_string()),
                custom_name: Some("fallback test".to_string()),
                identity_cwd: PathBuf::from("/tmp"),
                worktree_space: None,
                pin_order: None,
                appearance: None,
                public_pane_numbers: HashMap::new(),
                next_public_pane_number: 0,
                public_tab_numbers: Vec::new(),
                next_public_tab_number: 0,
                tabs: vec![TabSnapshot {
                    custom_name: None,
                    layout: LayoutSnapshot::Split {
                        direction: DirectionSnapshot::Horizontal,
                        ratio: 0.5,
                        first: Box::new(LayoutSnapshot::Pane(0)),
                        second: Box::new(LayoutSnapshot::Pane(1)),
                    },
                    panes,
                    zoomed: false,
                    focused: Some(0),
                    root_pane: Some(0),
                }],
                active_tab: 0,
            }],
            active: Some(0),
            selected: 0,
            sidebar_width: Some(26),
            sidebar_section_split: Some(0.5),
            collapsed_space_keys: std::collections::HashSet::new(),
            last_client_size: None,
        };

        let json = serde_json::to_string(&snap).unwrap();
        let restored = parse_snapshot(&json).unwrap();
        assert_eq!(restored.workspaces.len(), 1);
        assert_eq!(
            restored.workspaces[0].tabs[0].panes[&0].cwd,
            PathBuf::from("/tmp/this-directory-does-not-exist-for-herdr-test")
        );
    }
}
