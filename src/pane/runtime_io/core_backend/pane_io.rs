//! One pane on the herdr-core backend (openspec/changes/core-backend, D3-D8).
//!
//! A pane owns two threads, as a PTY pane owns its actor thread:
//! - the parse thread feeds the attach stream to the pane's `on_read`, writes
//!   the replies it returns, then returns CREDIT for the bytes it consumed, so a
//!   slow parser slows its own stream only (D3);
//! - the writer thread sends input, replies and resizes in order.
//!
//! Reconnecting after the connection drops goes through `Connector`, which the
//! caller provides, so tests can point it at a fake core.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tracing::{debug, warn};

use super::address::CoreAddress;
use super::client::{
    stream_channel, CoreClient, CoreError, StreamEvent, StreamEvents, StreamSink, CREDIT_WINDOW,
};
use super::frame::{kind, Frame};
use super::status_mirror::StatusMirror;
use crate::core_machine::panes::MachineLink;
use crate::core_machine::MachineName;
use crate::layout::PaneId;
use crate::pane::runtime_io::{
    CoreProgramRun, CoreRunCheck, CoreStatusRecord, CoreTerminalLink, ViewerDraft,
};
use crate::platform::{
    ChildExitReason, ProgramIdentity, ProgramLiveness, StartTokenLookup, SuspendCause,
};
use crate::pty::actor::{PtyReadResult, ReadCallback};
use crate::view::instance::FarInstance;

const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_QUEUE: usize = 1024;
/// How long a pane retries quickly after the connection drops before it says
/// core is not answering (a core update takes well under a second, Q6). It
/// keeps retrying after that, every `SLOW_RETRY` (core-phase3 D1a).
const REATTACH_LIMIT: Duration = Duration::from_secs(60);
const SLOW_RETRY: Duration = Duration::from_secs(10);
/// Scrollback lines asked for on a pane's first attach: more than any pane
/// keeps, so all of it arrives.
const FIRST_ATTACH_HISTORY_LINES: u32 = 1_000_000;

/// Returns a live client, reconnecting when the last one closed.
pub(crate) type Connector = Arc<dyn Fn() -> Result<CoreClient, CoreError> + Send + Sync>;

/// Told when core stops answering a pane (the unix ms it started) and when
/// it answers again (`None`), core-phase3 D1a.
pub(crate) type UnreachableCallback = Box<dyn FnMut(Option<u64>) + Send>;

/// Resizes the pane's grid to (rows, cols) on the parser thread, before the
/// bytes that follow a RESIZE frame are parsed (fork issue 523). Nothing is
/// sent to core: it already has the size.
pub(crate) type ResizeCallback = Box<dyn FnMut(u16, u16) + Send>;

/// How a pane reaches its terminal again after its stream ends, and how it
/// tells whether the program still runs (core-phase3 D1a). Tests shorten the
/// times and pass a fake process table.
#[derive(Clone, Copy)]
pub(crate) struct ReattachPolicy {
    pub limit: Duration,
    pub slow_retry: Duration,
    pub start_token: StartTokenLookup,
}

impl Default for ReattachPolicy {
    fn default() -> Self {
        Self {
            limit: REATTACH_LIMIT,
            slow_retry: SLOW_RETRY,
            start_token: crate::platform::process_start,
        }
    }
}

/// Where a pane's program runs (core-phase5 D5). Every pid- or
/// host-dependent call matches on it: a machine's pid is another host's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Host {
    Local,
    Machine(MachineName),
}

impl Host {
    fn of(address: &CoreAddress) -> Self {
        address.machine.clone().map_or(Self::Local, Self::Machine)
    }
}

/// The `herdr.session` value of a pane herdr runs on a machine:
/// `<label>@<core id>`, which no herdr build matches as its own (D5).
pub(crate) fn machine_owner_label(labels: &mut serde_json::Map<String, Value>, core_id: &str) {
    if let Some(Value::String(label)) = labels.get("herdr.session") {
        let owned = format!("{label}@{core_id}");
        labels.insert("herdr.session".into(), Value::String(owned));
    }
}

/// The record's address when it names a terminal on `on` (this Mac's own
/// core for `None`).
fn address_on<'a>(record: &'a Value, on: Option<&MachineName>) -> Option<&'a str> {
    let raw = record["address"].as_str()?;
    let address = CoreAddress::parse(raw).ok()?;
    (address.machine.as_ref() == on).then_some(raw)
}

/// Whether core lists `machine` as connected now. It only says which wait a
/// pane shows: core leaves the terminals of a machine that is not connected,
/// or not linked yet after a core restart, out of its answers (P5), so a
/// `not_found` is never final for a pane on a machine. A failed
/// `machine.list` is not connected.
fn machine_connected(client: &CoreClient, machine: &MachineName) -> bool {
    client
        .call("machine.list", json!({}), CALL_TIMEOUT)
        .is_ok_and(|listed| {
            listed["machines"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|record| record["name"] == machine.as_str() && record["state"] == "connected")
        })
}

/// What `terminal.run` needs for one pane.
pub(crate) struct CoreSpawn {
    pub pane_id: PaneId,
    /// The core session the terminal runs in, saved in the pane's link.
    pub session: String,
    /// The core machine it runs on; `None` for this Mac (core-phase5 D5).
    pub on: Option<MachineName>,
    pub argv: Vec<String>,
    pub cwd: Option<String>,
    pub env: serde_json::Map<String, Value>,
    pub labels: serde_json::Map<String, Value>,
    pub rows: u16,
    pub cols: u16,
}

/// A terminal an earlier server left running, to attach to again (D10).
pub(crate) struct CoreReattach {
    pub pane_id: PaneId,
    pub session: String,
    pub address: String,
    /// Labels the terminal must carry to be this pane's program.
    pub labels: serde_json::Map<String, Value>,
    /// The `herdr.launch` label of the run that started it, saved with the
    /// link: a pane on a machine attaches only to a terminal carrying it
    /// (security review M2). On this Mac too, where the link saved one: a
    /// terminal that shows another launch is another program (fork issue
    /// 320).
    pub launch: Option<String>,
    /// The program's pid the link saved (on a machine, the machine's),
    /// 0 when unknown: a terminal that shows another pid is another
    /// program (fork issue 320).
    pub pid: u32,
    pub rows: u16,
    pub cols: u16,
}

struct Attach {
    pane_id: PaneId,
    session: String,
    address: String,
    pid: u32,
    rows: u16,
    cols: u16,
    /// A terminal this call just started on this Mac is killed if the
    /// attach fails; one on a machine never is (security review M5).
    ours_to_kill: bool,
    /// The run's `herdr.launch` label.
    launch: Option<String>,
    /// The `herdr.launch` label the program's terminal carries, on this
    /// Mac too: what a guarded pane action names (core-phase5 D7, #316).
    run_launch: Option<String>,
    /// For a pane on a machine, the labels its terminal must carry.
    identity: Option<serde_json::Map<String, Value>>,
}

/// A pid from core, or 0 when it is missing or out of range (a pid_t is
/// signed; security review M2).
pub(super) fn core_pid(value: &Value) -> u32 {
    value
        .as_u64()
        .filter(|pid| (1..=i32::MAX as u64).contains(pid))
        .unwrap_or(0) as u32
}

/// Why a `terminal.get` record is not the pane's program, or `None` if it is.
pub(crate) fn reattach_refusal(
    record: &Value,
    labels: &serde_json::Map<String, Value>,
) -> Option<String> {
    let state = record["state"].as_str().unwrap_or("unknown");
    if state != "live" {
        return Some(format!("is {state}, not live"));
    }
    label_refusal(record, labels)
}

/// The first of `labels` the record does not carry, or `None`.
fn label_refusal(record: &Value, labels: &serde_json::Map<String, Value>) -> Option<String> {
    labels.iter().find_map(|(key, want)| {
        let have = &record["labels"][key];
        (have != want).then(|| format!("has label {key}={have}, not {want}"))
    })
}

/// The labels that show a terminal on a machine is this pane's program
/// (security review M2): the owner value, which names this core, and the
/// run's launch label, which no other run has. A far core whose state was
/// wiped can give the address to another terminal; that one carries
/// neither, and is never attached, taken as ended or killed. `None` when
/// the launch is unknown: nothing can show a terminal is the pane's then.
fn machine_identity(
    labels: &serde_json::Map<String, Value>,
    launch: Option<&str>,
) -> Option<serde_json::Map<String, Value>> {
    let mut identity = serde_json::Map::new();
    identity.insert(LAUNCH_LABEL.into(), Value::String(launch?.to_string()));
    if let Some(owner) = labels.get("herdr.session") {
        identity.insert("herdr.session".into(), owner.clone());
    }
    Some(identity)
}

/// Whether `record` shows the labels of `identity` (a pane on a machine)
/// or no identity is asked for (a pane on this Mac).
fn shows_identity(record: &Value, identity: Option<&serde_json::Map<String, Value>>) -> bool {
    identity.is_none_or(|identity| label_refusal(record, identity).is_none())
}

/// Why `record` shows another program than `attached`, the one the pane
/// attached to (fork issue 320), or `None` when it may be that one: a pid
/// both sides know that differs, or a `herdr.launch` label other than the
/// one the pane knows. Within one core server an address is never given to
/// another terminal, but a terminal someone set `keep` on gets a new
/// program there, with its labels and a new pid, and a core whose holders
/// are gone and whose state was wiped numbers from `t1` again (hc 0.1.21,
/// measured in fork issue 317). When the pane knows its pid, a record that
/// shows none (hc's `pid` may be null) does not show the pane's program
/// either (review P1); a pane that knows no pid yet takes one from its own
/// run's record (`adopt_pid`).
fn run_replaced(attached: &CoreProgramRun, record: &Value) -> Option<String> {
    let pid = core_pid(&record["pid"]);
    if attached.pid != 0 && pid != attached.pid {
        return Some(match pid {
            0 => format!(
                "shows no pid, so not the pane's program (pid {})",
                attached.pid
            ),
            pid => format!(
                "runs pid {pid}, not the pane's program (pid {})",
                attached.pid
            ),
        });
    }
    let launch = record["labels"][LAUNCH_LABEL].as_str();
    match &attached.launch {
        Some(want) if launch != Some(want.as_str()) => Some(format!(
            "has launch label {}, not the pane's {want}",
            launch.unwrap_or("none")
        )),
        _ => None,
    }
}

/// Whether `record` shows the run `saved` names: no pid or launch label
/// it knows differs (`run_replaced`). The known-session search takes only
/// such a terminal for a saved link (fork issue 320, review P1).
pub(crate) fn shows_run(saved: &CoreProgramRun, record: &Value) -> bool {
    run_replaced(saved, record).is_none()
}

/// Takes the pid `record` shows into `attached`, the run the pane attached
/// to, when it knew none yet: core answered `terminal.run` before the
/// program's pid was known (review P1). Only a record with the run's own
/// launch label gives it, so later compares (`run_replaced`) have a pid,
/// and a `keep` terminal's next program at the address, with the same
/// label and another pid, is never taken for the pane's.
fn adopt_pid(attached: &mut CoreProgramRun, record: &Value) {
    let own_run = attached.launch.is_some()
        && record["labels"][LAUNCH_LABEL].as_str() == attached.launch.as_deref();
    if attached.pid == 0 && own_run {
        attached.pid = core_pid(&record["pid"]);
    }
}

/// The other live terminals of this Mac's core labelled for the pane than
/// `address`, for a link saved without its run (`StartedCore::reattach`).
fn others_labelled(
    client: &CoreClient,
    address: &str,
    labels: &serde_json::Map<String, Value>,
) -> Result<Vec<String>, ReattachError> {
    let listed = client
        .call("terminal.list", json!({"labels": labels}), CALL_TIMEOUT)
        .map_err(ReattachError::Unreachable)?;
    Ok(listed["terminals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| record["state"] == "live" && label_refusal(record, labels).is_none())
        .filter_map(super::address::local_address)
        .filter(|other| *other != address)
        .map(str::to_string)
        .collect())
}

/// Whether core reports the record's program as ended: only a `finished`
/// record says so (hc 0.1.21: `state` is `live` or `finished`, and a
/// finished one has its `reason`, `exit_code` or `signal`). The only end
/// of a pane on a machine that herdr takes as final (core-phase5 D5).
fn finished(record: &Value) -> bool {
    record["state"] == "finished"
}

/// The exit a finished record reports; one with no known reason is an
/// interrupted program.
fn finished_exit(record: &Value) -> ChildExitReason {
    exit_reason(record).unwrap_or(ChildExitReason::Interrupted)
}

/// What a stream CLOSE says for a pane on `host` (core-phase5 D5). On this
/// Mac its reason is final as core gives it. On a machine a suspend cause
/// goes up as it is (the server makes the pane wait for its machine), and
/// any other end is final only on a finished record; a CLOSE without one
/// is asked about again (`None`).
fn close_exit(shared: &Shared, record: &Value) -> Option<ChildExitReason> {
    let exit = exit_reason(record)?;
    match shared.host {
        Host::Local => Some(exit),
        // A wait, never final: the server asks again with the labels.
        Host::Machine(_) if exit.suspend_cause().is_some() => Some(exit),
        // An end only for the pane's own terminal (security review M2).
        Host::Machine(_) if finished(record) && shared.shows_identity(record) => Some(exit),
        Host::Machine(_) => None,
    }
}

/// A pane on a machine reads its terminal (core-phase5 D5, positive
/// evidence): a live record with the pane's labels attaches, and a finished
/// one with them is the program's end. Nothing else is final: core leaves
/// out the terminals of a machine it has not linked again (P5), and may list
/// them before it has them all, so a `not_found`, a record labelled for
/// another pane or one in another state makes the pane wait and ask again.
/// Why a machine pane's terminal is not attached, as a wait: missing while
/// core has the machine connected, unreachable while it does not.
fn machine_missing(
    client: &CoreClient,
    machine: &MachineName,
    address: &str,
    why: &str,
) -> ReattachError {
    if machine_connected(client, machine) {
        ReattachError::Missing(format!("terminal {address} {why}"))
    } else {
        ReattachError::Unreachable(CoreError::Unavailable(format!(
            "{machine} is not connected; terminal {address} {why}"
        )))
    }
}

fn machine_record(
    client: &CoreClient,
    machine: &MachineName,
    address: &str,
    labels: &serde_json::Map<String, Value>,
) -> Result<Value, ReattachError> {
    let missing = |why: String| machine_missing(client, machine, address, &why);
    let record = match client.call("terminal.get", json!({"terminal": address}), CALL_TIMEOUT) {
        Ok(record) => record,
        Err(CoreError::Rpc { kind, .. }) if kind == "not_found" => {
            return Err(missing("is not listed by herdr-core".into()))
        }
        Err(err) => return Err(ReattachError::Unreachable(err)),
    };
    if let Some(refusal) = label_refusal(&record, labels) {
        return Err(missing(refusal));
    }
    if finished(&record) {
        let reason = record["reason"].as_str().unwrap_or("no reason given");
        return Err(ReattachError::Gone(format!(
            "terminal {address} has finished ({reason})"
        )));
    }
    if record["state"] != "live" {
        let state = record["state"].as_str().unwrap_or("unknown");
        return Err(missing(format!("is {state}")));
    }
    Ok(record)
}

enum WriteCmd {
    User(Bytes),
    Reply(Bytes),
    Submit {
        text: Bytes,
        enter: Bytes,
        delay: Duration,
        gate: Option<crate::pty::SubmitGate>,
        reply: std_mpsc::Sender<std::io::Result<()>>,
    },
    Resize {
        rows: u16,
        cols: u16,
        cell: (u32, u32),
        replies: Vec<Bytes>,
    },
    /// Labels merged into the terminal's own (`terminal.label`), off the
    /// server loop: a moved pane's `herdr.pane_id` (fork issue 347).
    Label(Value),
    /// The pane attached a new stream at `size` (rows, cols). The writer
    /// dropped any resize it took while the pane had no stream, so it sends
    /// the pane's size now when that is another (fork issue 408). Only the
    /// writer decides and sends a pane's resize, in the order the sizes
    /// came, so an older size never follows a newer one.
    Attached {
        size: (u16, u16),
    },
    /// Make the program repaint at `size` (rows, cols): a RESIZE one row
    /// (or column) smaller, then `size` again, so it gets SIGWINCH even
    /// though its size ends where it was (fork issue 522).
    Nudge {
        size: (u16, u16),
    },
}

/// The size a repaint nudge shrinks to first: one row less, or one column
/// less (never under 4) on a terminal of 2 rows or fewer. The same rule as
/// the PTY actor's nudge.
fn nudge_size((rows, cols): (u16, u16)) -> (u16, u16) {
    if rows > 2 {
        (rows - 1, cols)
    } else {
        (rows, cols.saturating_sub(1).max(4))
    }
}

/// How long the shrunk size stands before the real one goes again, so the
/// program sees two sizes and not one it already had.
const NUDGE_GAP: Duration = Duration::from_millis(30);

/// A draft typed through another viewer holds typed sends back only while it
/// is fresh (asked 2026-12-03: a stray key, or text meant for another window,
/// must not stop a send for good). A short draft (at most
/// [`VIEWER_SHORT_DRAFT_CHARS`] characters) is fresh for 10 s after its last
/// key, any other for 120 s; with no length from core every draft counts as
/// long. A send held back for [`VIEWER_MAX_WAIT_MS`] goes ahead anyway.
const VIEWER_SHORT_DRAFT_CHARS: u32 = 3;
const VIEWER_SHORT_DRAFT_WINDOW_MS: u64 = 10_000;
const VIEWER_DRAFT_WINDOW_MS: u64 = 120_000;
const VIEWER_MAX_WAIT_MS: u64 = 600_000;

struct Shared {
    pane_id: PaneId,
    session: String,
    address: String,
    host: Host,
    /// The machine's link state, for a pane on a machine: input waits for
    /// it (core-phase5 D5).
    machine: Option<Arc<MachineLink>>,
    /// The run's `herdr.launch` label, saved with a machine pane's link.
    launch: Option<String>,
    /// The program the pane attached to, as core showed it: the
    /// `herdr.launch` label its terminal carries (this Mac's panes too,
    /// `None` when core showed none), which a guarded pane action is
    /// checked against (core-phase5 D7, #316), and core's pid for it (on a
    /// machine the machine's, used for nothing but this comparison). A
    /// reattach and a plain close take only a terminal that still shows
    /// this program (fork issue 320). Its pid, when core gave none at
    /// attach, is taken from the first record of the pane's own run that
    /// shows one (`adopt_pid`, review P1).
    attached: Mutex<CoreProgramRun>,
    /// Set when core showed another program at the pane's address than
    /// `attached` (fork issue 320): the pane does not attach to it, sends
    /// it no input and never kills or sweeps it.
    replaced: AtomicBool,
    /// For a pane on a machine, the labels a terminal must show before it
    /// is attached, taken as ended or killed (security review M2).
    identity: Option<serde_json::Map<String, Value>>,
    /// The program as it was at attach, for telling a gone program from one
    /// core lost track of (core-phase3 D1a).
    program: Option<ProgramIdentity>,
    policy: ReattachPolicy,
    connector: Connector,
    link: Mutex<StreamLink>,
    /// Where the client routes this pane's stream; shutdown also uses it to
    /// end the parser without waiting for core's CLOSE.
    sink: StreamSink,
    /// The size last asked for, for a reattach.
    size: Mutex<(u16, u16)>,
    /// The size another viewer gave the terminal while it is the active one
    /// (rex-viewer D3): the pane's grid keeps it, and nothing is sent back
    /// until herdr's own rect changes. `None` while herdr sizes the terminal.
    followed: Mutex<Option<(u16, u16)>>,
    /// Core sends this pane's sizes in its stream, as RESIZE frames at the
    /// point the size changes (herdr-core#1, fork issue 523): the grid
    /// follows them there, and the viewer subscription's size events are not
    /// a second source. False on an older core, which keeps that path. Set
    /// by every attach, from its answer.
    in_band_size: AtomicBool,
    /// Those sizes are SIZE_CONTROL notices (fork issue 525): the stream has
    /// every byte and every size in the order core took them, with no
    /// repaint between, so a grid that follows both keeps core's history.
    size_control: AtomicBool,
    /// What core last said a person typed through another viewer (rex-viewer
    /// D7, `max.viewer_input`): its best guess that text is still unsent, and
    /// the unix ms of the last typing (0 while none was reported).
    viewer_draft: AtomicBool,
    viewer_input_ms: AtomicU64,
    /// The draft's length when core says, 0 while it does not.
    viewer_draft_len: AtomicU32,
    /// When the first send held back by the current draft was asked for
    /// (unix ms), 0 while none waits.
    viewer_held_since_ms: AtomicU64,
    /// Set when the pane shuts down: stream ends are then not reattached.
    closing: AtomicBool,
    /// Set when the next server takes the program over (`herdr server
    /// restart`, D10): dropping the pane then detaches without a kill.
    keep_on_drop: AtomicBool,
    /// The program's pid from core, 0 when unknown.
    pid: u32,
    /// The program's own terminal, pinned at attach (or at the first record
    /// when it had none yet): where mirrored status goes, and only while
    /// that same process owns it (core-status-mirror D4, security M1).
    terminal: Mutex<Option<crate::platform::ProcessTerminal>>,
    /// The latest status record to mirror, until the parser takes it: one
    /// slot, so a burst of changes never queues (core-status-mirror D3).
    mirror_slot: Mutex<Option<CoreStatusRecord>>,
    /// Set for a view server's pane (core-phase5 D6): it never becomes the
    /// terminal's active viewer, never ends its program.
    view: Option<ViewIo>,
    /// Set when a guarded close ended the program and swept its session
    /// before the pane left its layout (fork issue 321): dropping the pane
    /// then kills and sweeps nothing again.
    ended_by_close: AtomicBool,
}

/// The pane's connection to core and its stream's channel on it, read and
/// changed together. Core numbers channels per connection, from 1 on each,
/// so a number is the pane's only on the connection that gave it: after a
/// reconnect the pane's old number can be another pane's stream (fork issue
/// 408).
struct StreamLink {
    client: CoreClient,
    /// `None` while the pane has no stream on `client`: its terminal had
    /// finished at attach, its stream ended, or its connection was replaced
    /// and the pane has not attached again yet. Nothing is sent on a stream
    /// then: input is refused, and a resize waits in `Shared::size` for the
    /// next attach.
    channel: Option<u32>,
}

/// How a view's pane talks to its far terminal (core-phase5 D6 Size): the
/// attach is `resumed` at the far size, input goes as AUTOMATIC_INPUT only
/// (never DATA or FOCUS, either of which makes the view the active viewer
/// and resizes the far terminal), and a RESIZE goes only for a far size
/// different from the last one sent, so core records it without applying it
/// and no new size event follows (R7, R8).
struct ViewIo {
    /// Core's attach path does not take AUTOMATIC_INPUT: the pane attached
    /// `observe` and sends no input at all.
    read_only: bool,
    /// The size (rows, cols) last attached at or sent as RESIZE.
    sent: Mutex<(u16, u16)>,
    /// The far terminal the pane first attached to (security review M3):
    /// a reattach takes only that one, never another at its address.
    instance: FarInstance,
    /// Set when the terminal at the address is another one now (a far core
    /// reset gave the address to another program): the stream ends instead
    /// of attaching it, and the view binds the pane afresh, with its input
    /// held until a person's new click or focus.
    replaced: AtomicBool,
}

/// Where core said, in an attach answer, that the stream has its sizes.
#[derive(Clone, Copy, Default)]
struct StreamSizes {
    /// In the stream at all: SIZE_CONTROL or RESIZE frames.
    in_band: bool,
    /// As SIZE_CONTROL frames.
    control: bool,
}

impl StreamSizes {
    fn answered(attach: &Value) -> Self {
        let control = attach["size_control"] == true;
        Self {
            in_band: control || attach["resize_notifications"] == true,
            control,
        }
    }
}

impl Shared {
    /// Core sized the terminal to `rows` x `cols` (rex-viewer D3; in the
    /// stream since fork issue 523): the grid size the pane takes, `None`
    /// for a view or a size over the grid budget. herdr's own size, echoed
    /// back, means herdr sizes the terminal again; any other is another
    /// viewer's, followed with nothing sent back.
    fn follow_size(&self, rows: u16, cols: u16) -> Option<(u16, u16)> {
        if self.view.is_some() {
            return None;
        }
        if !crate::view::far_size_fits(rows, cols) {
            warn!(pane = self.pane_id.raw(), terminal = %self.address, rows, cols, "a core size over the grid budget; the pane keeps its last size");
            return None;
        }
        let mut followed = lock(&self.followed);
        if *lock(&self.size) == (rows, cols) {
            *followed = None;
        } else {
            *followed = Some((rows, cols));
        }
        Some((rows, cols))
    }

    fn client(&self) -> CoreClient {
        lock(&self.link).client.clone()
    }

    /// The connection and the pane's channel on it; `None` while the pane
    /// has no stream.
    fn stream(&self) -> Option<(CoreClient, u32)> {
        let link = lock(&self.link);
        link.channel.map(|channel| (link.client.clone(), channel))
    }

    /// The pane's stream ended or is being detached: nothing more is sent
    /// on it. Returns the connection and the channel it had there.
    fn take_stream(&self) -> Option<(CoreClient, u32)> {
        let mut link = lock(&self.link);
        link.channel
            .take()
            .map(|channel| (link.client.clone(), channel))
    }

    /// A fresh connection: the pane has no stream on it until it attaches.
    fn use_client(&self, client: CoreClient) {
        *lock(&self.link) = StreamLink {
            client,
            channel: None,
        };
    }

    /// The pane's stream is `channel` on `client` from now on, unless the
    /// pane is closing: false then, and the caller detaches the stream. A
    /// shutdown sets `closing` before it takes the stream under this lock,
    /// so either it finds this stream and detaches it, or this sees it
    /// closing (fork issue 408).
    fn attached_on(&self, client: &CoreClient, channel: u32) -> bool {
        let mut link = lock(&self.link);
        if self.closing.load(Ordering::Acquire) {
            return false;
        }
        *link = StreamLink {
            client: client.clone(),
            channel: stream_number(channel),
        };
        true
    }

    fn shows_identity(&self, record: &Value) -> bool {
        shows_identity(record, self.identity.as_ref())
    }

    /// Whether `record` shows another program than the pane attached to;
    /// if so, marks the pane replaced (fork issue 320).
    fn replaced_by(&self, record: &Value) -> bool {
        let why = {
            let mut attached = lock(&self.attached);
            let why = run_replaced(&attached, record);
            if why.is_none() {
                adopt_pid(&mut attached, record);
            }
            why
        };
        let Some(why) = why else {
            return false;
        };
        warn!(
            pane = self.pane_id.raw(),
            terminal = %self.address,
            why = %why,
            "the terminal at the pane's address runs another program now; not attached, sent nothing and never killed"
        );
        self.replaced.store(true, Ordering::Release);
        true
    }

    fn is_replaced(&self) -> bool {
        self.replaced.load(Ordering::Acquire)
    }

    /// The program the pane attached to, as it knows it now.
    fn attached(&self) -> CoreProgramRun {
        lock(&self.attached).clone()
    }

    /// Sends on the pane's stream; refused while it has none, so nothing
    /// goes on a number another stream holds, nor on channel 0, which
    /// carries core's JSON-RPC (fork issue 408).
    fn send(&self, frame_kind: u8, payload: Vec<u8>) -> Result<(), CoreError> {
        let Some((client, channel)) = self.stream() else {
            return Err(CoreError::Unavailable(format!(
                "the pane has no stream to terminal {} now; not sent",
                self.address
            )));
        };
        client.send(&Frame::new(channel, frame_kind, payload))
    }
}

/// An attach answer's channel as a stream: 0 is core's JSON-RPC, no stream.
fn stream_number(channel: u32) -> Option<u32> {
    (channel != 0).then_some(channel)
}

/// Detaches stream `channel` on `client`, routed to `sink`. Its route goes
/// first, and only while it is still `sink`'s, so no other stream's route
/// is touched (fork issue 408).
fn detach(client: &CoreClient, channel: u32, sink: &StreamSink) {
    let Some(channel) = stream_number(channel) else {
        return;
    };
    client.forget_stream_of(channel, sink);
    let _ = client.send(&Frame::new(channel, kind::CLOSE, Vec::new()));
}

pub(crate) struct CorePaneIo {
    shared: Arc<Shared>,
    /// Taken on shutdown, so the writer thread ends with the parser.
    writer: Mutex<Option<mpsc::Sender<WriteCmd>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Maps a stream CLOSE reason or a finished terminal record to an exit
/// (core-phase3 D1). The program's own end, or a person's kill, ends the
/// pane; a runtime that ended the program suspends it. `None`: not an exit
/// (our own detach, or a record still live).
pub(crate) fn exit_reason(record: &Value) -> Option<ChildExitReason> {
    let reason = record.get("reason")?.as_str()?;
    let signal = record.get("signal").is_some_and(|signal| !signal.is_null());
    Some(match reason {
        "exited" | "killed" if signal => ChildExitReason::Interrupted,
        "exited" | "killed" => ChildExitReason::Exited,
        "holder_lost" => ChildExitReason::Suspended(SuspendCause::HolderLost),
        "host_shutdown" => ChildExitReason::Suspended(SuspendCause::HostShutdown),
        "server_stop" => ChildExitReason::Suspended(SuspendCause::CoreStopped),
        "stopped_by_restart" => ChildExitReason::Suspended(SuspendCause::StoppedByRestart),
        _ => ChildExitReason::Interrupted,
    })
}

/// The label that names one `terminal.run`, so a launch whose answer was
/// lost can be found again (security review M3, Sol H7).
const LAUNCH_LABEL: &str = crate::view::instance::LAUNCH_LABEL;

/// The terminals of `listed` started for `launch` on `on` (this Mac's core
/// for `None`). A record of another host is left out even with the same
/// label: its pid is that host's (core-phase5 F1).
fn launched_on<'a>(listed: &'a Value, launch: &str, on: Option<&MachineName>) -> Vec<&'a Value> {
    listed["terminals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|terminal| terminal["labels"][LAUNCH_LABEL] == launch)
        .filter(|terminal| address_on(terminal, on).is_some())
        .collect()
}

/// Why a core start failed, and whether core may run the program anyway
/// (security review M3, Sol H7).
#[derive(Debug)]
pub(crate) enum StartFailure {
    /// Core never ran the program, or ended it and said so: the pane may
    /// start it on the PTY.
    NotStarted(CoreError),
    /// Core may run the program: starting it anywhere else could make a
    /// second copy.
    Unknown(CoreError),
    /// Core did not answer the run in the time the main loop gives a new pane
    /// (`soon.rs`). What still comes up is ended; the PTY would be a second
    /// copy.
    TooSlow(CoreError),
}

impl StartFailure {
    fn into_error(self) -> CoreError {
        match self {
            Self::NotStarted(err) | Self::Unknown(err) | Self::TooSlow(err) => err,
        }
    }
}

/// What core said to `terminal.kill`, which returns the terminal as it
/// observed it (core-phase3 D9, roundtable item 8).
#[derive(Debug)]
pub(crate) enum KillOutcome {
    /// The terminal's record says `finished`.
    Finished,
    /// Core no longer knows the terminal.
    NotFound,
    /// Core answered, and the terminal still runs.
    Live,
    /// Core shows another program at the pane's address than the one the
    /// pane attached to: nothing was killed, and nothing may be swept by
    /// the pane's pid (fork issue 320).
    Replaced,
    /// No answer, or an error: core may still run the program.
    Failed(CoreError),
}

impl KillOutcome {
    pub(super) fn from_answer(answer: Result<Value, CoreError>) -> Self {
        match answer {
            Ok(record) if record["state"] == "finished" => Self::Finished,
            Ok(_) => Self::Live,
            Err(CoreError::Rpc { kind, .. }) if kind == "finished" => Self::Finished,
            Err(CoreError::Rpc { kind, .. }) if kind == "not_found" => Self::NotFound,
            Err(err) => Self::Failed(err),
        }
    }

    /// Core confirms the program ended: only `finished` or `not_found`.
    pub(crate) fn ended(&self) -> bool {
        matches!(self, Self::Finished | Self::NotFound)
    }

    /// No answer: core may have ended the program, or may still run it.
    pub(crate) fn maybe_ended(&self) -> bool {
        matches!(self, Self::Failed(_))
    }
}

impl std::fmt::Display for KillOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Finished => write!(f, "herdr-core ended the terminal"),
            Self::NotFound => write!(f, "herdr-core no longer knows the terminal"),
            Self::Live => write!(f, "herdr-core says the terminal still runs"),
            Self::Replaced => write!(
                f,
                "herdr-core runs another program at the terminal now; it was not killed"
            ),
            Self::Failed(err) => write!(f, "{err}"),
        }
    }
}

/// Why core's record of `address`, read on `client` by `deadline`, is not
/// the live program with pid `pid` and launch label `launch`, or `Ok` when
/// it is. A pid of 0 or a missing label vouches for no program, and a
/// record over the small-reply bound is no answer (fork issue 321).
fn live_run_refusal(
    client: &CoreClient,
    address: &str,
    pid: u32,
    launch: &str,
    deadline: Instant,
) -> Result<(), String> {
    let record = client
        .call_small_by("terminal.get", json!({"terminal": address}), deadline)
        .map_err(|err| format!("could not be read from Herdr Core ({err})"))?;
    if record["state"] != "live" {
        return Err(format!(
            "is {} in Herdr Core, not live",
            record["state"].as_str().unwrap_or("unknown")
        ));
    }
    let live_pid = core_pid(&record["pid"]);
    if pid == 0 || live_pid != pid || record["labels"][LAUNCH_LABEL].as_str() != Some(launch) {
        return Err("runs another program in Herdr Core now than the one asked for".into());
    }
    Ok(())
}

/// A guarded close's `terminal.kill`, answered by `deadline` with a small
/// reply (fork issue 321).
fn kill_terminal_by(client: &CoreClient, address: &str, deadline: Instant) -> KillOutcome {
    KillOutcome::from_answer(client.call_small_by(
        "terminal.kill",
        json!({"terminal": address}),
        deadline,
    ))
}

fn kill_terminal(client: &CoreClient, address: &str) -> KillOutcome {
    KillOutcome::from_answer(client.call(
        "terminal.kill",
        json!({"terminal": address}),
        CALL_TIMEOUT,
    ))
}

/// A core terminal that is running and attached, before the pane hands over
/// its callbacks. Splitting the spawn this way keeps the callbacks with the
/// caller until core has said yes, so a refusal can fall back to the PTY.
pub(crate) struct StartedCore {
    shared: Arc<Shared>,
    events_rx: StreamEvents,
    automatic_input: bool,
}

impl StartedCore {
    /// Runs the program as a core terminal and attaches to it (D4). The pid is
    /// published once the stream exists and before the parser starts, so the
    /// first chunk always sees it.
    pub(crate) fn start(
        spawn: CoreSpawn,
        child_pid: &AtomicU32,
        connector: Connector,
    ) -> Result<Self, StartFailure> {
        Self::start_with(spawn, child_pid, connector, ReattachPolicy::default())
    }

    /// A start falls back to the PTY only when core certainly runs nothing
    /// for it: core was not reached, refused the run, or confirmed it ended
    /// the program. A run whose answer was lost is found again by its launch
    /// label and attached (security review M3, Sol H7).
    pub(crate) fn start_with(
        spawn: CoreSpawn,
        child_pid: &AtomicU32,
        connector: Connector,
        policy: ReattachPolicy,
    ) -> Result<Self, StartFailure> {
        let client = connector().map_err(StartFailure::NotStarted)?;
        let mut labels = spawn.labels.clone();
        // A caller that may have to end the run itself knows its label.
        let launch = match labels.get(LAUNCH_LABEL).and_then(Value::as_str) {
            Some(launch) => launch.to_string(),
            None => crate::platform::random_token().map_err(|err| {
                StartFailure::NotStarted(CoreError::Unavailable(format!("no launch id: {err}")))
            })?,
        };
        labels.insert(LAUNCH_LABEL.into(), Value::String(launch.clone()));
        if spawn.on.is_some() {
            let core_id = client.core_id().ok_or_else(|| {
                StartFailure::NotStarted(CoreError::Unavailable(
                    "herdr-core gave no id, which a pane on a machine is labelled with".into(),
                ))
            })?;
            machine_owner_label(&mut labels, core_id);
        }
        let identity = spawn
            .on
            .as_ref()
            .and_then(|_| machine_identity(&labels, Some(&launch)));
        let mut params = json!({
            "argv": spawn.argv,
            "cwd": spawn.cwd,
            "env": spawn.env,
            "labels": labels,
            "size": {"cols": spawn.cols, "rows": spawn.rows},
            "no_parent": true,
            "no_notify": true,
            "keep": false,
        });
        if let Some(on) = &spawn.on {
            params["on"] = Value::String(on.as_str().to_string());
        }
        let reply = client.call("terminal.run", params, CALL_TIMEOUT);
        let started = match reply {
            // A machine's run answers with its terminal's labels: an address
            // without the launch label is not this run's (security review M2),
            // and is neither attached nor killed.
            Ok(record) if !shows_identity(&record, identity.as_ref()) => {
                return Err(StartFailure::Unknown(CoreError::Rpc {
                    kind: "protocol".into(),
                    message: format!(
                        "terminal.run answered with a terminal not labelled for this launch: {}",
                        record["address"]
                    ),
                }))
            }
            Ok(record) => address_on(&record, spawn.on.as_ref())
                .map(|address| (address.to_string(), core_pid(&record["pid"])))
                .ok_or_else(|| CoreError::Rpc {
                    kind: "protocol".into(),
                    message: format!("terminal.run returned no address: {record}"),
                }),
            Err(err @ CoreError::Rpc { .. }) => return Err(StartFailure::NotStarted(err)),
            Err(err) => Err(err),
        };
        let attach = |address: String, pid: u32| Attach {
            pane_id: spawn.pane_id,
            session: spawn.session.clone(),
            address,
            pid,
            rows: spawn.rows,
            cols: spawn.cols,
            ours_to_kill: true,
            launch: spawn.on.as_ref().map(|_| launch.clone()),
            run_launch: Some(launch.clone()),
            identity: identity.clone(),
        };
        match started {
            Ok((address, pid)) => {
                Self::attach(client, attach(address, pid), child_pid, connector, policy)
            }
            Err(err) => {
                warn!(
                    pane = spawn.pane_id.raw(),
                    err = %err,
                    "terminal.run gave no answer; looking for the launch in herdr-core"
                );
                let found = connector().and_then(|client| {
                    let listed = client.call(
                        "terminal.list",
                        json!({"labels": {LAUNCH_LABEL: launch}}),
                        CALL_TIMEOUT,
                    )?;
                    Ok((client, listed))
                });
                let (client, listed) = found.map_err(|_| StartFailure::Unknown(err.clone()))?;
                let ours = launched_on(&listed, &launch, spawn.on.as_ref());
                match ours.as_slice() {
                    [one] => {
                        let address = one["address"]
                            .as_str()
                            .ok_or_else(|| StartFailure::Unknown(err.clone()))?
                            .to_string();
                        let pid = core_pid(&one["pid"]);
                        Self::attach(client, attach(address, pid), child_pid, connector, policy)
                    }
                    // None listed proves nothing: a slow run may land after
                    // the list.
                    _ => Err(StartFailure::Unknown(err)),
                }
            }
        }
    }

    /// Attaches to a terminal an earlier server left running (D10 "Arriving").
    /// It must still be live and carry `labels`, or it is not this pane's
    /// program. A refusal never kills the terminal, since it may be someone
    /// else's. The error says what core answered, so the caller can tell a
    /// gone program from an unreachable core (core-phase3 D1b).
    pub(crate) fn reattach(
        target: CoreReattach,
        child_pid: &AtomicU32,
        connector: Connector,
    ) -> Result<Self, ReattachError> {
        let address = CoreAddress::parse(&target.address)
            .map_err(|err| ReattachError::NotOurs(format!("terminal {}: {err}", target.address)))?;
        let client = connector().map_err(ReattachError::Unreachable)?;
        // A pane on a machine carries the owner label (core-phase5 D5): the
        // far herdr's own pane with our plain labels is not ours (F1).
        let mut labels = target.labels.clone();
        let mut identity = None;
        if let Some(machine) = &address.machine {
            let core_id = client.core_id().ok_or_else(|| {
                ReattachError::Unreachable(CoreError::Unavailable(
                    "herdr-core gave no id, which a pane on a machine is labelled with".into(),
                ))
            })?;
            machine_owner_label(&mut labels, core_id);
            // Without its run's launch label nothing can show a terminal
            // there is this pane's: it waits, and nothing is attached,
            // taken as ended or killed (security review M2).
            let Some(launch) = target.launch.as_deref() else {
                return Err(machine_missing(
                    &client,
                    machine,
                    &target.address,
                    "was saved without its launch label",
                ));
            };
            labels.insert(LAUNCH_LABEL.into(), Value::String(launch.to_string()));
            identity = machine_identity(&labels, Some(launch));
        }
        let record = match &address.machine {
            Some(machine) => machine_record(&client, machine, &target.address, &labels)?,
            None => match client.call(
                "terminal.get",
                json!({"terminal": target.address}),
                CALL_TIMEOUT,
            ) {
                Ok(record) => match reattach_refusal(&record, &labels) {
                    None => record,
                    Some(refusal) => {
                        let message = format!("terminal {} {refusal}", target.address);
                        return Err(if record["state"] == "live" {
                            ReattachError::NotOurs(message)
                        } else {
                            ReattachError::Gone(message)
                        });
                    }
                },
                Err(CoreError::Rpc { kind, message }) if kind == "not_found" => {
                    return Err(ReattachError::Gone(message))
                }
                Err(err) => return Err(ReattachError::Unreachable(err)),
            },
        };
        // A link saved without its run's pid and launch label (written
        // before fork issue 320, or for a run core showed neither of) has
        // nothing to compare the record with (review P1). The rule: it
        // attaches only when its terminal is the one live terminal of this
        // Mac's core labelled for the pane, since a pane has one run; the
        // pane then takes that record's pid and launch label, so every
        // later reattach, save and close compares them. With another one
        // labelled for the pane, which is the pane's is not known: neither
        // is attached or killed (`Replaced`), and a restore's search finds
        // both and waits for a person (`Conflict`), so the pane is kept and
        // never started fresh over them. A pane on a machine never gets
        // here without its launch (above).
        if address.machine.is_none() && target.pid == 0 && target.launch.is_none() {
            let others = others_labelled(&client, &target.address, &labels)?;
            if !others.is_empty() {
                return Err(ReattachError::Replaced(format!(
                    "terminal {} was saved without its run's pid or launch label, and {} carry the pane's labels too",
                    target.address,
                    others.join(", ")
                )));
            }
        }
        // The address may hold another program than the link saved, even
        // one with the pane's labels (fork issue 320): it is not attached.
        let saved = CoreProgramRun {
            launch: target.launch.clone(),
            pid: target.pid,
        };
        if let Some(why) = run_replaced(&saved, &record) {
            return Err(ReattachError::Replaced(format!(
                "terminal {} {why}",
                target.address
            )));
        }
        let pid = core_pid(&record["pid"]);
        Self::attach(
            client,
            Attach {
                pane_id: target.pane_id,
                session: target.session,
                address: target.address,
                pid,
                rows: target.rows,
                cols: target.cols,
                ours_to_kill: false,
                launch: target.launch.clone().filter(|_| identity.is_some()),
                run_launch: record["labels"][LAUNCH_LABEL].as_str().map(str::to_string),
                identity,
            },
            child_pid,
            connector,
            ReattachPolicy::default(),
        )
        .map_err(|failure| ReattachError::Unreachable(failure.into_error()))
    }

    fn attach(
        client: CoreClient,
        attach: Attach,
        child_pid: &AtomicU32,
        connector: Connector,
        policy: ReattachPolicy,
    ) -> Result<Self, StartFailure> {
        let Attach {
            pane_id,
            session,
            address,
            pid,
            rows,
            cols,
            ours_to_kill,
            launch,
            run_launch,
            identity,
        } = attach;
        let host = match CoreAddress::parse(&address) {
            Ok(parsed) => Host::of(&parsed),
            Err(err) => {
                return Err(StartFailure::Unknown(CoreError::Rpc {
                    kind: "protocol".into(),
                    message: err.to_string(),
                }))
            }
        };
        let mut attached = CoreProgramRun {
            launch: run_launch,
            pid,
        };
        // A machine's pid is a process of another host: no local fact, sweep
        // or status write may use it (core-phase5 D5, F1).
        let pid = match &host {
            Host::Local => pid,
            Host::Machine(machine) => {
                debug!(pane = pane_id.raw(), %machine, far_pid = pid, "pane on a core machine");
                0
            }
        };
        let machine = match &host {
            Host::Local => None,
            Host::Machine(name) => Some(crate::core_machine::panes::link(name)),
        };
        let (events_tx, events_rx) = stream_channel();
        let (channel, automatic_input, sizes) = match client.attach(
            // Output printed before this attach has scrolled past the first
            // paint's screen: ask for the history too, or the pane loses it.
            // A reattach inside one pane's life does not, so lines are not
            // shown twice (D5); a new server's pane starts empty, so it does.
            // Sizes come in the stream where core supports it (fork issues
            // 523 and 525).
            json!({"terminal": address, "cols": cols, "rows": rows,
                   "history": FIRST_ATTACH_HISTORY_LINES, "untracked_input": true,
                   "size_control": client.size_control(), "resize_notifications": true}),
            events_tx.clone(),
            CALL_TIMEOUT,
        ) {
            // The stream is to the terminal the answer names: on a machine,
            // it must show the pane's launch, or it is detached unused
            // (security review M2); on any host, the program the pane
            // asked for (fork issue 320).
            Ok(attach)
                if !shows_identity(&attach["terminal"], identity.as_ref())
                    || run_replaced(&attached, &attach["terminal"]).is_some() =>
            {
                let channel = attach["channel"].as_u64().unwrap_or(0) as u32;
                detach(&client, channel, &events_tx);
                return Err(StartFailure::Unknown(CoreError::Rpc {
                    kind: "protocol".into(),
                    message: format!(
                        "terminal {address} does not show the program this pane asked for"
                    ),
                }));
            }
            Ok(attach) => {
                // The run's own terminal (checked above): a pid core had not
                // given with the run is taken from it (review P1).
                adopt_pid(&mut attached, &attach["terminal"]);
                (
                    attach["channel"].as_u64().unwrap_or(0) as u32,
                    client.automatic_input() && attach["automatic_input"] == true,
                    StreamSizes::answered(&attach),
                )
            }
            // A program that ended before we attached (a quick command): the
            // pane still opens, shows its last screen and reports the exit, as
            // a PTY pane does. Channel 0 marks "no stream".
            Err(CoreError::Rpc { kind, .. }) if kind == "finished" => {
                queue_finished(&client, &address, &events_tx);
                (0, false, StreamSizes::default())
            }
            Err(err) => {
                // Do not leave a program running that no pane shows; one
                // core does not confirm ended may still run. A program on a
                // machine is never killed for a failed setup: only a
                // person's close ends it (security review M5).
                if matches!(host, Host::Machine(_)) {
                    return Err(StartFailure::Unknown(err));
                }
                if ours_to_kill && !kill_terminal(&client, &address).ended() {
                    return Err(StartFailure::Unknown(err));
                }
                return Err(StartFailure::NotStarted(err));
            }
        };
        // Core attached it (or answered that it finished): the machine is
        // connected now. A failed attach leaves the mark as it was.
        if let Some(link) = &machine {
            link.set_connected(true);
        }
        if pid > 0 {
            child_pid.store(pid, Ordering::Release);
            crate::logging::pane_spawned(pane_id.raw(), pid);
        }
        Ok(Self {
            shared: Arc::new(Shared {
                pane_id,
                session,
                address,
                host,
                machine,
                launch,
                attached: Mutex::new(attached),
                replaced: AtomicBool::new(false),
                identity,
                program: ProgramIdentity::of(pid, policy.start_token),
                policy,
                connector,
                link: Mutex::new(StreamLink {
                    client,
                    channel: stream_number(channel),
                }),
                sink: events_tx,
                size: Mutex::new((rows, cols)),
                followed: Mutex::new(None),
                in_band_size: AtomicBool::new(sizes.in_band),
                size_control: AtomicBool::new(sizes.control),
                viewer_draft: AtomicBool::new(false),
                viewer_input_ms: AtomicU64::new(0),
                viewer_draft_len: AtomicU32::new(0),
                viewer_held_since_ms: AtomicU64::new(0),
                closing: AtomicBool::new(false),
                keep_on_drop: AtomicBool::new(false),
                pid,
                terminal: Mutex::new(
                    (pid > 0)
                        .then(|| crate::platform::ProcessTerminal::of(pid))
                        .flatten(),
                ),
                mirror_slot: Mutex::new(None),
                view: None,
                ended_by_close: AtomicBool::new(false),
            }),
            events_rx,
            automatic_input,
        })
    }

    /// Attaches a view server's pane to a far terminal (core-phase5 D6
    /// Size) at the far size `(rows, cols)` read from `terminal.get` just
    /// before (`view_far_size`), `resumed`, so the attach takes no size;
    /// `observe` (read-only) when core's attach path does not take
    /// AUTOMATIC_INPUT. Nothing is started, labelled or killed: the far herdr
    /// owns the terminal.
    pub(crate) fn view(
        pane_id: PaneId,
        session: String,
        address: String,
        (rows, cols): (u16, u16),
        connector: Connector,
    ) -> Result<Self, StartFailure> {
        let parsed = CoreAddress::parse(&address).map_err(|err| {
            StartFailure::NotStarted(CoreError::Rpc {
                kind: "protocol".into(),
                message: err.to_string(),
            })
        })?;
        let Some(machine) = parsed.machine else {
            return Err(StartFailure::NotStarted(CoreError::Unavailable(format!(
                "{address} is not a terminal of a machine"
            ))));
        };
        let client = connector().map_err(StartFailure::NotStarted)?;
        let (events_tx, events_rx) = stream_channel();
        let attach = |observe: bool| {
            let mut params = json!({"terminal": address, "cols": cols, "rows": rows,
                "history": FIRST_ATTACH_HISTORY_LINES, "resumed": true, "untracked_input": true});
            if observe {
                params["observe"] = Value::Bool(true);
            }
            client.attach(params, events_tx.clone(), CALL_TIMEOUT)
        };
        let first = attach(false).map_err(StartFailure::NotStarted)?;
        let mut channel = first["channel"].as_u64().unwrap_or(0) as u32;
        let read_only = !(client.automatic_input() && first["automatic_input"] == true);
        if read_only {
            // Typing as DATA would make the view the active viewer and
            // resize the far terminal (R7): watch only.
            detach(&client, channel, &events_tx);
            let observed = attach(true).map_err(StartFailure::NotStarted)?;
            channel = observed["channel"].as_u64().unwrap_or(0) as u32;
            warn!(pane = pane_id.raw(), %address, "herdr-core's path to the machine takes no automatic input; the view is read-only");
        }
        // The terminal this pane is bound to (review M3), as the attach
        // answer describes it, or as core lists it when that has no record.
        let instance = if first["terminal"].is_object() {
            FarInstance::of(&first["terminal"])
        } else {
            client
                .call("terminal.get", json!({"terminal": address}), CALL_TIMEOUT)
                .map(|record| FarInstance::of(&record))
                .unwrap_or_else(|_| FarInstance::unknown())
        };
        let link = crate::core_machine::panes::link(&machine);
        link.set_connected(true);
        debug!(pane = pane_id.raw(), %address, rows, cols, read_only, ?instance, "view attached");
        Ok(Self {
            shared: Arc::new(Shared {
                pane_id,
                session,
                address,
                host: Host::Machine(machine),
                machine: Some(link),
                // The far herdr labelled the terminal; the view checks none.
                launch: None,
                attached: Mutex::new(CoreProgramRun::default()),
                replaced: AtomicBool::new(false),
                identity: None,
                program: None,
                policy: ReattachPolicy::default(),
                connector,
                link: Mutex::new(StreamLink {
                    client,
                    channel: stream_number(channel),
                }),
                sink: events_tx,
                size: Mutex::new((rows, cols)),
                followed: Mutex::new(None),
                // A view follows its far size its own way (`follow_far_size`).
                in_band_size: AtomicBool::new(false),
                size_control: AtomicBool::new(false),
                viewer_draft: AtomicBool::new(false),
                viewer_input_ms: AtomicU64::new(0),
                viewer_draft_len: AtomicU32::new(0),
                viewer_held_since_ms: AtomicU64::new(0),
                closing: AtomicBool::new(false),
                // The far herdr owns the program: nothing here ends it.
                keep_on_drop: AtomicBool::new(true),
                pid: 0,
                terminal: Mutex::new(None),
                mirror_slot: Mutex::new(None),
                view: Some(ViewIo {
                    read_only,
                    sent: Mutex::new((rows, cols)),
                    instance,
                    replaced: AtomicBool::new(false),
                }),
                ended_by_close: AtomicBool::new(false),
            }),
            events_rx,
            automatic_input: !read_only,
        })
    }

    /// Starts the pane's parser and writer threads.
    /// [`Self::into_pane_sized`] with no grid to resize: tests that watch
    /// only the bytes.
    #[cfg(test)]
    pub(crate) fn into_pane(
        self,
        on_read: ReadCallback,
        on_exit: Box<dyn FnOnce(ChildExitReason) + Send>,
        on_unreachable: UnreachableCallback,
        child_wait_completed: Arc<AtomicBool>,
    ) -> std::io::Result<CorePaneIo> {
        self.into_pane_sized(
            on_read,
            Box::new(|_, _| {}),
            on_exit,
            on_unreachable,
            child_wait_completed,
        )
    }

    /// [`Self::into_pane`] with the grid resize that in-stream sizes call
    /// (fork issue 523).
    pub(crate) fn into_pane_sized(
        self,
        on_read: ReadCallback,
        on_resize: ResizeCallback,
        on_exit: Box<dyn FnOnce(ChildExitReason) + Send>,
        on_unreachable: UnreachableCallback,
        child_wait_completed: Arc<AtomicBool>,
    ) -> std::io::Result<CorePaneIo> {
        let Self {
            shared,
            events_rx,
            automatic_input,
        } = self;
        let (writer, writer_rx) = mpsc::channel(WRITE_QUEUE);
        let started =
            spawn_writer(Arc::clone(&shared), writer_rx, automatic_input).and_then(|()| {
                spawn_parser(
                    Arc::clone(&shared),
                    events_rx,
                    writer.clone(),
                    on_read,
                    on_resize,
                    on_exit,
                    on_unreachable,
                    child_wait_completed,
                )
            });
        if let Err(err) = started {
            abandon_setup(&shared);
            return Err(std::io::Error::other(err.to_string()));
        }
        // Another viewer may size this terminal: one thread per server tells
        // the app (rex-viewer D3). A view follows its far size its own way.
        if shared.view.is_none() && shared.host == Host::Local {
            super::viewer_follow::ensure_started();
        }
        Ok(CorePaneIo {
            shared,
            writer: Mutex::new(Some(writer)),
        })
    }
}

/// The pane's threads did not start: no pane shows its terminal. On this
/// Mac it is killed, as before; on a machine it is only detached, and its
/// program runs on there, since only a person's close ends one (security
/// review M5).
fn abandon_setup(shared: &Shared) {
    if shared.host == Host::Local {
        let _ = kill_terminal(&shared.client(), &shared.address);
    } else if let Some((client, channel)) = shared.take_stream() {
        detach(&client, channel, &shared.sink);
    }
}

impl StartedCore {
    /// Ends the live program of this Mac's core that carries `launch`, and never
    /// another. Whether there was one; an error when core does not say that it
    /// ended.
    pub(super) fn end_launched(connector: &Connector, launch: &str) -> Result<bool, CoreError> {
        let client = connector()?;
        let labels = json!({"labels": {LAUNCH_LABEL: launch}});
        let listed = client.call("terminal.list", labels, CALL_TIMEOUT)?;
        let ours = launched_on(&listed, launch, None);
        let live = ours.iter().find(|record| record["state"] == "live");
        let Some(address) = live.and_then(|record| record["address"].as_str()) else {
            return Ok(false);
        };
        let outcome = kill_terminal(&client, address);
        if outcome.ended() {
            return Ok(true);
        }
        Err(CoreError::Unavailable(outcome.to_string()))
    }
}

impl CorePaneIo {
    fn queue(&self, cmd: WriteCmd) -> Result<(), mpsc::error::TrySendError<WriteCmd>> {
        match lock(&self.writer).as_ref() {
            Some(writer) => writer.try_send(cmd),
            None => Err(mpsc::error::TrySendError::Closed(cmd)),
        }
    }

    /// The machine this pane runs on, `None` on this Mac.
    pub(crate) fn machine(&self) -> Option<&MachineName> {
        match &self.shared.host {
            Host::Local => None,
            Host::Machine(machine) => Some(machine),
        }
    }

    /// Input to a pane whose machine is away is not sent: it would land on
    /// a screen nobody sees. It posts a wake instead (core-phase5 D5).
    fn machine_away(&self) -> bool {
        match &self.shared.machine {
            Some(link) if !link.connected() => {
                link.wake();
                true
            }
            _ => false,
        }
    }

    /// A view's pane: the far size its grid keeps (rows, cols), whatever
    /// the view's own pane rect is (core-phase5 D6).
    pub(crate) fn view_size(&self) -> Option<(u16, u16)> {
        self.shared.view.as_ref().map(|_| *lock(&self.shared.size))
    }

    /// A view's pane that sends no input (core's path takes no automatic
    /// input).
    pub(crate) fn view_read_only(&self) -> bool {
        self.shared.view.as_ref().is_some_and(|view| view.read_only)
    }

    /// A view's pane whose far address now holds another terminal than the
    /// one it attached to (review M3): its stream ended for that.
    pub(crate) fn view_replaced(&self) -> bool {
        self.shared
            .view
            .as_ref()
            .is_some_and(|view| view.replaced.load(Ordering::Acquire))
    }

    /// The far program a view's pane is bound to (security review M3),
    /// `None` for any other pane.
    pub(crate) fn view_instance(&self) -> Option<FarInstance> {
        self.shared.view.as_ref().map(|view| view.instance.clone())
    }

    /// Whether this is a view server's pane.
    pub(crate) fn is_view(&self) -> bool {
        self.shared.view.is_some()
    }

    /// Whether core showed another program at this pane's address than the
    /// one it attached to (fork issue 320): nothing is sent to it, and
    /// neither a kill nor a sweep reaches it.
    pub(crate) fn replaced(&self) -> bool {
        self.shared.is_replaced()
    }

    fn replaced_input_error(&self) -> String {
        format!(
            "terminal {} runs another program now than this pane's; the input was not sent",
            self.shared.address
        )
    }

    pub(crate) fn try_send_bytes(
        &self,
        bytes: Bytes,
    ) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        if self.view_read_only() {
            return Err(mpsc::error::TrySendError::Closed(bytes));
        }
        if self.machine_away() || self.replaced() {
            return Err(mpsc::error::TrySendError::Closed(bytes));
        }
        self.queue(WriteCmd::User(bytes)).map_err(|err| match err {
            mpsc::error::TrySendError::Full(WriteCmd::User(bytes)) => {
                mpsc::error::TrySendError::Full(bytes)
            }
            mpsc::error::TrySendError::Closed(WriteCmd::User(bytes)) => {
                mpsc::error::TrySendError::Closed(bytes)
            }
            // Only User commands are sent here.
            mpsc::error::TrySendError::Full(_) | mpsc::error::TrySendError::Closed(_) => {
                mpsc::error::TrySendError::Closed(Bytes::new())
            }
        })
    }

    pub(crate) fn write_terminal_response(&self, response: impl FnOnce() -> Option<Bytes>) {
        if let Some(bytes) = response() {
            let _ = self.queue(WriteCmd::Reply(bytes));
        }
    }

    #[cfg(test)]
    pub(crate) fn queue_user_input_submission(
        &self,
        text: Bytes,
        enter: Bytes,
        delay: Duration,
    ) -> std::io::Result<std_mpsc::Receiver<std::io::Result<()>>> {
        self.queue_user_input_submission_gated(text, enter, delay, None)
    }

    /// As `queue_user_input_submission`, with a check the writer runs right
    /// before the Enter (fork issue 514).
    pub(crate) fn queue_user_input_submission_gated(
        &self,
        text: Bytes,
        enter: Bytes,
        delay: Duration,
        gate: Option<crate::pty::SubmitGate>,
    ) -> std::io::Result<std_mpsc::Receiver<std::io::Result<()>>> {
        if self.machine_away() {
            return Err(std::io::Error::other(format!(
                "{} is not connected; the input was not sent",
                self.machine().map_or("the machine", MachineName::as_str)
            )));
        }
        if self.replaced() {
            return Err(std::io::Error::other(self.replaced_input_error()));
        }
        let (reply, reply_rx) = std_mpsc::channel();
        self.queue(WriteCmd::Submit {
            text,
            enter,
            delay,
            gate,
            reply,
        })
        .map_err(|_| std::io::Error::other("herdr-core pane input queue is full or closed"))?;
        Ok(reply_rx)
    }

    pub(crate) fn resize(
        &self,
        rows: u16,
        cols: u16,
        cell_width_px: u32,
        cell_height_px: u32,
        replies: Vec<Bytes>,
    ) {
        // A view's grid follows the far size, clamped to the pane minimum
        // here; that grid size is never the view's RESIZE (`follow_far_size`
        // sends the far size itself).
        if self.shared.view.is_some() {
            return;
        }
        *lock(&self.shared.size) = (rows, cols);
        *lock(&self.shared.followed) = None;
        let _ = self.queue(WriteCmd::Resize {
            rows,
            cols,
            cell: (cell_width_px, cell_height_px),
            replies,
        });
    }

    /// Whether this pane's stream has core's sizes as SIZE_CONTROL notices, so
    /// the grid waits for them there. Resized any earlier, it wraps what core
    /// had drawn for the old size and keeps lines in the history twice (fork
    /// issue 556). False with no stream: nothing is on its way then, and the
    /// reattach asks for the last size.
    pub(crate) fn sizes_in_stream(&self) -> bool {
        self.shared.view.is_none()
            && self.shared.size_control.load(Ordering::Acquire)
            && self.shared.stream().is_some()
    }

    /// Asks core for herdr's size, or tells it a new cell size, and leaves
    /// the grid to the notice that answers ([`Self::sizes_in_stream`]). A
    /// size that could not be queued is not kept, so the next layout pass
    /// asks for it again.
    pub(crate) fn ask_size(&self, rows: u16, cols: u16, cell: (u32, u32), new_cell: bool) {
        let asked = std::mem::replace(&mut *lock(&self.shared.size), (rows, cols));
        if asked == (rows, cols) && !new_cell {
            return;
        }
        let queued = self.queue(WriteCmd::Resize {
            rows,
            cols,
            cell,
            replies: Vec::new(),
        });
        if queued.is_err() {
            *lock(&self.shared.size) = asked;
        } else if asked != (rows, cols) {
            *lock(&self.shared.followed) = None;
        }
    }

    /// Makes the program repaint at herdr's size (fork issue 522): core
    /// sizes the terminal one row smaller and back, and the program redraws
    /// for the SIGWINCH. Nothing for a view, whose size is the far side's.
    pub(crate) fn nudge_child_redraw(&self) {
        if self.shared.view.is_some() {
            return;
        }
        let size = *lock(&self.shared.size);
        let _ = self.queue(WriteCmd::Nudge { size });
    }

    /// A view's pane takes the far terminal's new size (core-phase5 D6
    /// Size, R8): it is the size the grid keeps, and the view echoes it,
    /// exactly as core gave it, as RESIZE when it differs from the last one
    /// sent. False, and nothing changes, for any other pane or for a size
    /// over the view's grid budget (security review M4).
    pub(crate) fn follow_far_size(&self, rows: u16, cols: u16) -> bool {
        if self.shared.view.is_none() {
            return false;
        }
        if !crate::view::far_size_fits(rows, cols) {
            warn!(pane = self.shared.pane_id.raw(), terminal = %self.shared.address, rows, cols, "a far size over the view's budget; the pane keeps its last size");
            return false;
        }
        *lock(&self.shared.size) = (rows, cols);
        let _ = self.queue(WriteCmd::Resize {
            rows,
            cols,
            cell: (0, 0),
            replies: Vec::new(),
        });
        true
    }

    /// Core says another viewer sized this pane's terminal (rex-viewer D3):
    /// the grid size the pane takes, `None` for a view (its own rule) or a
    /// size over the grid budget. A size herdr sent itself means herdr sizes
    /// the terminal again, and a size from another viewer is followed with
    /// nothing sent back: no side answers a size event with a resize.
    ///
    /// A pane whose core sends sizes in its stream (fork issue 523) takes
    /// them there, in stream order, and ignores this event.
    pub(crate) fn follow_core_size(&self, rows: u16, cols: u16) -> Option<(u16, u16)> {
        if self.shared.in_band_size.load(Ordering::Acquire) {
            return None;
        }
        self.shared.follow_size(rows, cols)
    }

    /// Core reported typing through another viewer of this pane's terminal
    /// (rex-viewer D7): herdr never sees those keys, so its guard for typed
    /// sends learns of a draft here.
    pub(crate) fn note_viewer_input(&self, draft: bool, at_ms: u64, draft_len: Option<u32>) {
        self.shared.viewer_draft.store(draft, Ordering::Release);
        self.shared.viewer_input_ms.store(at_ms, Ordering::Release);
        self.shared
            .viewer_draft_len
            .store(draft_len.unwrap_or(0), Ordering::Release);
        if !draft {
            self.shared.viewer_held_since_ms.store(0, Ordering::Release);
        }
    }

    /// Whether a typed send may go at `now_ms` (unix ms), asked once per
    /// send: a fresh draft holds it back (the first refusal starts its wait),
    /// a stale one, or one that held a send for [`VIEWER_MAX_WAIT_MS`],
    /// lets it go ahead after the line is cleared, and the wait ends with
    /// that send. `Clear` while core reported no draft, as on a core without
    /// `max.viewer_input`.
    pub(crate) fn viewer_draft_at(&self, now_ms: u64) -> ViewerDraft {
        if !self.shared.viewer_draft.load(Ordering::Acquire) {
            return ViewerDraft::Clear;
        }
        let at_ms = self.shared.viewer_input_ms.load(Ordering::Acquire);
        let chars =
            Some(self.shared.viewer_draft_len.load(Ordering::Acquire)).filter(|len| *len > 0);
        let window = if chars.is_some_and(|len| len <= VIEWER_SHORT_DRAFT_CHARS) {
            VIEWER_SHORT_DRAFT_WINDOW_MS
        } else {
            VIEWER_DRAFT_WINDOW_MS
        };
        let held_since = self.shared.viewer_held_since_ms.load(Ordering::Acquire);
        let waited_too_long =
            held_since != 0 && now_ms.saturating_sub(held_since) >= VIEWER_MAX_WAIT_MS;
        if now_ms.saturating_sub(at_ms) >= window || waited_too_long {
            self.shared.viewer_held_since_ms.store(0, Ordering::Release);
            return ViewerDraft::Stale { chars, at_ms };
        }
        if held_since == 0 {
            self.shared
                .viewer_held_since_ms
                .store(now_ms, Ordering::Release);
        }
        ViewerDraft::Fresh
    }

    /// [`Self::viewer_draft_at`] for now.
    pub(crate) fn viewer_draft(&self) -> ViewerDraft {
        self.viewer_draft_at(unix_ms_now())
    }

    /// Herdr's own size while the grid follows another viewer's (rex-viewer
    /// D3), else `None`. Herdr's input (DATA) makes core size the terminal
    /// to herdr's size again at once, and the program repaints for it right
    /// away, before core's size event reaches the grid: so the pane takes
    /// its size back before it sends (fork issue 513).
    pub(crate) fn own_size_while_following(&self) -> Option<(u16, u16)> {
        if self.shared.view.is_some() {
            return None;
        }
        let followed = lock(&self.shared.followed).is_some();
        followed.then(|| *lock(&self.shared.size))
    }

    /// The grid size for herdr's rect (`rows` x `cols`): the size another
    /// viewer gave the terminal while herdr's rect is the one it last asked
    /// for, else the rect itself, and herdr sizes the terminal again from
    /// there (rex-viewer D3).
    pub(crate) fn grid_size_for_rect(&self, rows: u16, cols: u16) -> (u16, u16) {
        if self.shared.view.is_some() {
            return (rows, cols);
        }
        match *lock(&self.shared.followed) {
            Some(followed) if *lock(&self.shared.size) == (rows, cols) => followed,
            _ => (rows, cols),
        }
    }

    /// Stops this pane's streams and threads without ending the program (a
    /// shutdown or a handoff detach). The program keeps running in core.
    /// The parser and writer end here, not on core's CLOSE: once the stream
    /// is forgotten, that CLOSE is never routed to the pane.
    pub(crate) fn shutdown(&self) {
        if self.shared.closing.swap(true, Ordering::AcqRel) {
            return;
        }
        // Only the pane's own stream, on the connection that gave it: with
        // none (a reconnect not attached yet), nothing is detached, since
        // its old number may be another pane's now (fork issue 408). An
        // attach in flight detaches the stream it gets (`attached_on`).
        if let Some((client, channel)) = self.shared.take_stream() {
            detach(&client, channel, &self.shared.sink);
        }
        let _ = self.shared.sink.send(StreamEvent::Close(Value::Null));
        lock(&self.writer).take();
    }

    /// The terminal in core, saved with the pane (D10, core-phase3 D1b).
    pub(crate) fn link(&self) -> CoreTerminalLink {
        CoreTerminalLink {
            agent: None,
            session: self.shared.session.clone(),
            address: self.shared.address.clone(),
            program: self.shared.program,
            // This Mac's panes save their run's label too, so a restore
            // attaches only to that run (fork issue 320).
            launch: self
                .shared
                .launch
                .clone()
                .or_else(|| self.shared.attached().launch),
            far_pid: match self.shared.host {
                Host::Local => None,
                Host::Machine(_) => Some(self.shared.attached().pid).filter(|pid| *pid > 0),
            },
            machine_cwd: None,
        }
    }

    /// The program's run as core showed it at attach: its terminal's
    /// `herdr.launch` label and its pid (core-phase5 D7, #316).
    pub(crate) fn run(&self) -> CoreProgramRun {
        CoreProgramRun {
            launch: self.shared.attached().launch,
            pid: self.shared.pid,
        }
    }

    /// Labels the terminal for the pane's public id now (fork issue 347): a
    /// pane moved to another workspace gets another id, and a terminal still
    /// labelled for the old one is not attached again by the next server's
    /// restore. This Mac's terminals only: a view's far herdr and a machine
    /// pane's own rules keep theirs.
    pub(crate) fn relabel_pane_id(&self, public_pane_id: &str) {
        if self.is_view() || self.shared.host != Host::Local {
            return;
        }
        let _ = self.queue(WriteCmd::Label(json!({"herdr.pane_id": public_pane_id})));
    }

    /// The core session and address of the pane's terminal.
    pub(crate) fn location(&self) -> (&str, &str) {
        (&self.shared.session, &self.shared.address)
    }

    /// Whether dropping the pane leaves the program running (D10).
    pub(crate) fn set_keep_on_drop(&self, keep: bool) {
        self.shared.keep_on_drop.store(keep, Ordering::Release);
    }

    pub(crate) fn kept_on_drop(&self) -> bool {
        self.shared.keep_on_drop.load(Ordering::Acquire)
    }

    /// Mirrors `record` into core through the program's terminal once the
    /// pane's output allows it (core-status-mirror D3). Replaces a record not
    /// yet written; wakes the parser only when the slot was empty.
    pub(crate) fn mirror_status(&self, record: CoreStatusRecord) {
        let was_empty = lock(&self.shared.mirror_slot).replace(record).is_none();
        if was_empty {
            let _ = self.shared.sink.send(StreamEvent::Wake);
        }
    }

    /// Ends the program in core (D8's first half; the local sweep follows in
    /// `terminate_session`) and says what core observed. On a machine, only
    /// a terminal core shows live with the pane's launch label is killed: a
    /// far core whose state was wiped can have given the address to another
    /// (security review M2). On any host, only one that still shows the
    /// program the pane attached to (fork issue 320). Core has no kill bound
    /// to a label or pid (hc 0.1.21), so the check and the kill are two
    /// calls.
    pub(crate) fn kill(&self) -> KillOutcome {
        // A view's close is a detach: the far herdr owns the program (D6).
        if self.is_view() {
            return KillOutcome::Live;
        }
        // Another program at the address is never killed (fork issue 320):
        // the pane never showed it, so no person closed it.
        if self.replaced() {
            return KillOutcome::Replaced;
        }
        let client = self.shared.client();
        let record = match client.call(
            "terminal.get",
            json!({"terminal": self.shared.address}),
            CALL_TIMEOUT,
        ) {
            Ok(record) => record,
            Err(err) => return KillOutcome::from_answer(Err(err)),
        };
        if !self.shared.shows_identity(&record) {
            return KillOutcome::Failed(CoreError::Unavailable(format!(
                "terminal {} is not shown to carry this pane's launch label; not killed",
                self.shared.address
            )));
        }
        if finished(&record) {
            return KillOutcome::Finished;
        }
        if self.shared.replaced_by(&record) {
            return KillOutcome::Replaced;
        }
        kill_terminal(&client, &self.shared.address)
    }

    /// For a guarded pane action (core-phase5 D7, fork issue 317 M1): core's
    /// live record of the pane's terminal, read now on the pane's current
    /// connection, shows the program `check` names (its address, a pid that
    /// is not 0 and its `herdr.launch` label). The pid and label herdr
    /// cached at attach are not enough: after core reconnects, the address
    /// can hold another program. `Err` says why not.
    pub(crate) fn check_live_run(&self, check: CoreRunCheck<'_>) -> Result<(), String> {
        let client = self.guarded_client(check)?;
        live_run_refusal(
            &client,
            &self.shared.address,
            check.pid,
            check.launch,
            Instant::now() + CALL_TIMEOUT,
        )
    }

    /// A guarded close's kill (fork issues 317 M1 and 321): the check of
    /// `check_live_run`, then `terminal.kill`, both on one connection, one
    /// call after the other, both answered by `deadline`, the close's one
    /// deadline (fork issue 321). `Err` is the check's refusal, nothing
    /// killed; `Ok` says what core observed of the kill. Core has no kill bound to
    /// a pid or a label (hc 0.1.21), so the check and the kill are two
    /// calls: within one core server an address is never given to another
    /// terminal, but a terminal someone set `keep` on gets a new program at
    /// the same address (measured on hc 0.1.21), and one that does so
    /// between these two calls would be killed.
    pub(crate) fn kill_checked(
        &self,
        check: CoreRunCheck<'_>,
        deadline: Instant,
    ) -> Result<KillOutcome, String> {
        let client = self.guarded_client(check)?;
        live_run_refusal(
            &client,
            &self.shared.address,
            check.pid,
            check.launch,
            deadline,
        )?;
        Ok(kill_terminal_by(&client, &self.shared.address, deadline))
    }

    /// Whether `check` names this pane's own terminal in this Mac's core,
    /// the only programs a guarded action acts on. `Err` says why not.
    pub(crate) fn guarded_target(&self, check: CoreRunCheck<'_>) -> Result<(), String> {
        if self.is_view() || self.shared.machine.is_some() {
            return Err("is not a program of this Mac's Herdr Core".into());
        }
        if self.shared.address != check.terminal {
            return Err(format!("shows another terminal than {}", check.terminal));
        }
        Ok(())
    }

    /// The connection a guarded action reads the program on, once
    /// `guarded_target` allows it.
    fn guarded_client(&self, check: CoreRunCheck<'_>) -> Result<CoreClient, String> {
        self.guarded_target(check)?;
        Ok(self.shared.client())
    }

    /// Records that a guarded close ended the program and swept its
    /// session: the pane's drop does neither again (fork issue 321).
    pub(crate) fn mark_ended_by_close(&self) {
        self.shared.ended_by_close.store(true, Ordering::Release);
    }

    /// Whether a guarded close already ended the program.
    pub(crate) fn ended_by_close(&self) -> bool {
        self.shared.ended_by_close.load(Ordering::Acquire)
    }

    /// The core server's and its holders' pids, for the sweep guard (D8).
    pub(crate) fn core_pids(&self) -> Vec<u32> {
        let Ok(status) = self
            .shared
            .client()
            .call("server.status", json!({}), CALL_TIMEOUT)
        else {
            return Vec::new();
        };
        status_pids(&status)
    }

    /// `core_pids` for a guarded close: answered by its `deadline`, with a
    /// small reply (fork issue 321). No answer is no pids: no sweep.
    pub(crate) fn core_pids_by(&self, deadline: Instant) -> Vec<u32> {
        self.shared
            .client()
            .call_small_by("server.status", json!({}), deadline)
            .map(|status| status_pids(&status))
            .unwrap_or_default()
    }
}

/// The core server's and its holders' pids in a `server.status` answer.
pub(super) fn status_pids(status: &Value) -> Vec<u32> {
    let mut pids: Vec<u32> = status["holders"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|holder| core_pid(&holder["pid"]))
        .filter(|pid| *pid != 0)
        .collect();
    let server = core_pid(&status["pid"]);
    if server != 0 {
        pids.push(server);
    }
    pids
}

/// A far terminal's size (rows, cols) for a view's pane, from
/// `terminal.get`; refused unless it is live.
pub(crate) fn view_far_size(connector: &Connector, address: &str) -> Result<(u16, u16), CoreError> {
    let record = connector()?.call("terminal.get", json!({"terminal": address}), CALL_TIMEOUT)?;
    if record["state"] != "live" {
        return Err(CoreError::Rpc {
            kind: "finished".into(),
            message: format!("{address} is not live"),
        });
    }
    let far = |key: &str| {
        record[key]
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .filter(|value| *value > 0)
    };
    let (rows, cols) = (far("rows").unwrap_or(24), far("cols").unwrap_or(80));
    // Checked before any grid is built at it (security review M4).
    if !crate::view::far_size_fits(rows, cols) {
        return Err(CoreError::Rpc {
            kind: "too_large".into(),
            message: format!(
                "{address} is {cols}x{rows}, larger than a view shows ({}x{} and {} cells at most)",
                crate::view::MAX_FAR_COLS,
                crate::view::MAX_FAR_ROWS,
                crate::view::MAX_FAR_CELLS
            ),
        });
    }
    Ok((rows, cols))
}

/// Queues a finished terminal's last screen and its exit for the parser.
fn queue_finished(client: &CoreClient, address: &str, events: &StreamSink) {
    let screen = client
        .call("terminal.read", json!({"terminal": address}), CALL_TIMEOUT)
        .ok()
        .and_then(|read| read["text"].as_str().map(str::to_string))
        .unwrap_or_default();
    if !screen.is_empty() {
        let _ = events.send(StreamEvent::Data(screen.replace('\n', "\r\n").into_bytes()));
    }
    let record = client
        .call("terminal.get", json!({"terminal": address}), CALL_TIMEOUT)
        .unwrap_or_else(|_| json!({"reason": "exited"}));
    let _ = events.send(StreamEvent::Close(record));
}

/// Sends a submission: its text, unless it has none, and after `delay` its
/// Enter, when `gate` lets it.
fn submit(
    shared: &Shared,
    input_kind: u8,
    text: &Bytes,
    enter: &Bytes,
    delay: Duration,
    gate: Option<crate::pty::SubmitGate>,
) -> std::io::Result<()> {
    let send = |bytes: &Bytes| {
        shared
            .send(input_kind, bytes.to_vec())
            .map_err(std::io::Error::other)
    };
    if !text.is_empty() {
        send(text)?;
    }
    std::thread::sleep(delay);
    if let Some(gate) = gate {
        gate()?;
    }
    send(enter)
}

fn spawn_writer(
    shared: Arc<Shared>,
    mut rx: mpsc::Receiver<WriteCmd>,
    automatic_input: bool,
) -> Result<(), CoreError> {
    let name = format!("herdr-core-w-{}", shared.pane_id.raw());
    std::thread::Builder::new()
        .name(name)
        .spawn(move || {
            let reply_kind = if automatic_input {
                kind::AUTOMATIC_INPUT
            } else {
                kind::DATA
            };
            if let Some(view) = &shared.view {
                return view_writer(&shared, view, rx);
            }
            while let Some(cmd) = rx.blocking_recv() {
                // Input meant for the pane's program reaches no other one at
                // its address (fork issue 320).
                let replaced = shared.is_replaced();
                match cmd {
                    WriteCmd::User(_) | WriteCmd::Reply(_) if replaced => {}
                    WriteCmd::User(bytes) => {
                        let _ = shared.send(kind::DATA, bytes.to_vec());
                    }
                    WriteCmd::Reply(bytes) => {
                        let _ = shared.send(reply_kind, bytes.to_vec());
                    }
                    WriteCmd::Submit { reply, .. } if replaced => {
                        let _ = reply.send(Err(std::io::Error::other(format!(
                            "terminal {} runs another program now than this pane's; the input was not sent",
                            shared.address
                        ))));
                    }
                    WriteCmd::Submit {
                        text,
                        enter,
                        delay,
                        gate,
                        reply,
                    } => {
                        let result = submit(&shared, kind::DATA, &text, &enter, delay, gate);
                        let _ = reply.send(result);
                    }
                    WriteCmd::Resize {
                        rows,
                        cols,
                        cell,
                        replies,
                    } => {
                        // With no stream, the size waits in `size` for the
                        // next attach: it asks for it, or the writer sends
                        // it after, when it came in flight (`Attached`).
                        if let Some((client, channel)) = shared.stream() {
                            let _ = client.send(&Frame::resize(channel, cols, rows));
                            if cell.0 > 0 && cell.1 > 0 {
                                let facts = json!({"cell": [cell.0, cell.1]}).to_string();
                                let _ = client.send(&Frame::new(channel, kind::FACTS, facts));
                            }
                        }
                        for reply in replies {
                            let _ = shared.send(reply_kind, reply.to_vec());
                        }
                    }
                    // Another program at the address keeps its labels.
                    WriteCmd::Label(_) if replaced => {}
                    WriteCmd::Label(labels) => {
                        let answer = shared.client().call(
                            "terminal.label",
                            json!({"terminal": shared.address, "labels": labels}),
                            CALL_TIMEOUT,
                        );
                        if let Err(err) = answer {
                            warn!(pane = shared.pane_id.raw(), terminal = %shared.address, err = %err, "could not relabel the pane's herdr-core terminal");
                        }
                    }
                    // A pane never sized yet, or one too small to shrink.
                    WriteCmd::Nudge { size }
                        if size.0 == 0 || size.1 == 0 || nudge_size(size) == size => {}
                    WriteCmd::Nudge { size } => {
                        if let Some((client, channel)) = shared.stream() {
                            let (rows, cols) = nudge_size(size);
                            let _ = client.send(&Frame::resize(channel, cols, rows));
                            std::thread::sleep(NUDGE_GAP);
                            let _ = client.send(&Frame::resize(channel, size.1, size.0));
                        }
                    }
                    WriteCmd::Attached { size } => {
                        let (rows, cols) = *lock(&shared.size);
                        if (rows, cols) != size {
                            if let Some((client, channel)) = shared.stream() {
                                let _ = client.send(&Frame::resize(channel, cols, rows));
                            }
                        }
                    }
                }
            }
        })
        .map(|_| ())
        .map_err(|err| CoreError::Unavailable(format!("writer thread: {err}")))
}

/// A view's writer (core-phase5 D6 Size): keys, pastes and mouse reports
/// go as AUTOMATIC_INPUT, which core delivers without making the view the
/// active viewer; a read-only view sends none. A view sends no terminal
/// reply at all (DA, DSR, `?u`, OSC 10/11, XTVERSION, mode 2031/2048, a
/// resize's report): the far herdr answers its own programs, and a reply
/// from here would be input no person typed, a second answer, or one to a
/// query replayed from history. A resize carries the far size (the grid
/// keeps it) and goes as RESIZE only when it differs from the last one sent,
/// so core records it and emits no event; no FACTS frame, no FOCUS frame,
/// no DATA ever.
fn view_writer(shared: &Shared, view: &ViewIo, mut rx: mpsc::Receiver<WriteCmd>) {
    // Input typed for a far terminal goes to no other one (review M3): once
    // the address holds another program, nothing is sent.
    let replaced = || view.replaced.load(Ordering::Acquire);
    let typed = |bytes: &Bytes| {
        if !view.read_only && !replaced() {
            let _ = shared.send(kind::AUTOMATIC_INPUT, bytes.to_vec());
        }
    };
    while let Some(cmd) = rx.blocking_recv() {
        match cmd {
            WriteCmd::User(bytes) => typed(&bytes),
            // The far herdr labels its own terminals.
            WriteCmd::Reply(_) | WriteCmd::Label(_) => {}
            // A view's size is the far terminal's: it is never nudged.
            WriteCmd::Nudge { .. } => {}
            WriteCmd::Submit {
                text,
                enter,
                delay,
                gate,
                reply,
            } => {
                let result = if view.read_only {
                    Err(std::io::Error::other(
                        "this view is read-only: herdr-core's path takes no automatic input",
                    ))
                } else if replaced() {
                    Err(std::io::Error::other(
                        "the far terminal at this address is another program now",
                    ))
                } else {
                    submit(shared, kind::AUTOMATIC_INPUT, &text, &enter, delay, gate)
                };
                let _ = reply.send(result);
            }
            WriteCmd::Resize {
                rows,
                cols,
                cell: _,
                replies: _,
            } => send_view_size(shared, view, (rows, cols)),
            // Core has the size the new stream attached at, or a resize this
            // writer sent on the new stream before this command: which one
            // is unknown here, so the far size the view follows now always
            // goes, and core ends at it.
            WriteCmd::Attached { size: _ } => {
                let (rows, cols) = *lock(&shared.size);
                *lock(&view.sent) = (rows, cols);
                if let Some((client, channel)) = shared.stream() {
                    let _ = client.send(&Frame::resize(channel, cols, rows));
                }
            }
        }
    }
}

/// Sends `size` (rows, cols) as the view's RESIZE when it differs from the
/// last one sent. Only the view's writer calls it, in the order the sizes
/// came, so no older size follows a newer one. A size taken with no stream
/// is recorded but not sent; the next attach's `Attached` sends the size
/// the view follows then.
fn send_view_size(shared: &Shared, view: &ViewIo, (rows, cols): (u16, u16)) {
    let changed = {
        let mut sent = lock(&view.sent);
        std::mem::replace(&mut *sent, (rows, cols)) != (rows, cols)
    };
    if !changed {
        return;
    }
    #[cfg(test)]
    test_gate::reached(shared.pane_id, &format!("view resize {rows}x{cols}"));
    if let Some((client, channel)) = shared.stream() {
        let _ = client.send(&Frame::resize(channel, cols, rows));
    }
}

/// Bytes a pane consumed but has not credited back yet. Credit goes back in
/// batches of `CREDIT_BATCH`, not per chunk: each CREDIT frame wakes core, and
/// a chunk is often one line (V12). Batching cannot stall a stream: core
/// stops only when `CREDIT_WINDOW` bytes are outstanding, and fewer than
/// `CREDIT_BATCH` of those are consumed-but-owed, so the rest is still to be
/// read, and reading it sends the credit.
#[derive(Default)]
struct CreditBatch {
    channel: u32,
    owed: u32,
}

const CREDIT_BATCH: u32 = CREDIT_WINDOW / 4;

impl CreditBatch {
    /// Records `bytes` consumed on `channel`; returns the credit to send now.
    /// Channel 0 is "no stream". A new channel (a reattach) starts with a
    /// fresh window, so what the old one was owed is dropped.
    fn consumed(&mut self, channel: u32, bytes: u32) -> Option<u32> {
        if channel != self.channel {
            self.channel = channel;
            self.owed = 0;
        }
        if channel == 0 {
            return None;
        }
        self.owed = self.owed.saturating_add(bytes);
        (self.owed >= CREDIT_BATCH).then(|| std::mem::take(&mut self.owed))
    }
}

fn spawn_parser(
    shared: Arc<Shared>,
    events: StreamEvents,
    writer: mpsc::Sender<WriteCmd>,
    mut on_read: ReadCallback,
    mut on_resize: ResizeCallback,
    on_exit: Box<dyn FnOnce(ChildExitReason) + Send>,
    mut on_unreachable: UnreachableCallback,
    child_wait_completed: Arc<AtomicBool>,
) -> Result<(), CoreError> {
    let name = format!("herdr-core-r-{}", shared.pane_id.raw());
    std::thread::Builder::new()
        .name(name)
        .spawn(move || {
            let mut on_exit = Some(on_exit);
            // A suspend cause for a pane on a machine goes up as it is: the
            // server makes that pane wait for its machine, never starts it
            // again here (core-phase5 D5). A stop of this Mac's core says
            // nothing about the program there.
            let mut finish = |reason: ChildExitReason, ended_here: bool| {
                // Only this Mac's own terminals say its core was stopped: a
                // machine's `server_stop` is the far core's (security
                // review M3).
                if reason == ChildExitReason::Suspended(SuspendCause::CoreStopped)
                    && shared.host == Host::Local
                {
                    super::note_stopped_by_person(&shared.session);
                }
                // A machine pane whose program core reports finished has
                // nothing to kill, and a kill by its address could reach a
                // terminal that took it over. After a suspend cause its
                // program may run on: the server keeps it for the wait it
                // starts, so a person's close racing this still ends it (D5).
                if ended_here && matches!(shared.host, Host::Machine(_)) {
                    shared.keep_on_drop.store(true, Ordering::Release);
                }
                child_wait_completed.store(true, Ordering::Release);
                if let Some(on_exit) = on_exit.take() {
                    on_exit(reason);
                }
            };
            let mut credit = CreditBatch::default();
            let mut mirror = StatusMirror::default();
            loop {
                let event = match mirror.wake_in(Instant::now()) {
                    None => match events.recv() {
                        Ok(event) => event,
                        Err(_) => return,
                    },
                    Some(wait) => match events.recv_timeout(wait) {
                        Ok(event) => event,
                        Err(std_mpsc::RecvTimeoutError::Timeout) => {
                            write_mirrored_status(&shared, &mut mirror);
                            continue;
                        }
                        Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
                    },
                };
                match event {
                    StreamEvent::Wake => {
                        if let Some(record) = lock(&shared.mirror_slot).take() {
                            mirror.offer(record);
                        }
                        write_mirrored_status(&shared, &mut mirror);
                    }
                    // In stream order (fork issue 523): the grid takes the
                    // size before the repaint that follows is parsed.
                    StreamEvent::Resize { cols, rows, vacant } => {
                        if let Some((rows, cols)) = shared.follow_size(rows, cols) {
                            on_resize(rows, cols);
                        }
                        // The small viewer left: herdr sizes the terminal
                        // again, and core's notice brings the grid back
                        // (fork issue 560).
                        if vacant && shared.view.is_none() {
                            let (own_rows, own_cols) = *lock(&shared.size);
                            if (own_rows, own_cols) != (rows, cols) {
                                let _ = writer.try_send(WriteCmd::Resize {
                                    rows: own_rows,
                                    cols: own_cols,
                                    cell: (0, 0),
                                    replies: Vec::new(),
                                });
                            }
                        }
                    }
                    StreamEvent::Data(bytes) => {
                        mirror.observe(&bytes, Instant::now());
                        let consumed = bytes.len() as u32;
                        let PtyReadResult { terminal_responses } = on_read(&bytes);
                        // A view answers no query (see `view_writer`): its
                        // replies are not even queued, so a history replayed
                        // at attach cannot fill the queue ahead of a key.
                        if shared.view.is_none() {
                            for reply in terminal_responses {
                                let _ = writer.try_send(WriteCmd::Reply(reply));
                            }
                        }
                        let stream = shared.stream();
                        let channel = stream.as_ref().map_or(0, |(_, channel)| *channel);
                        if let (Some(bytes), Some((client, _))) =
                            (credit.consumed(channel, consumed), &stream)
                        {
                            let _ = client.send(&Frame::credit(channel, bytes));
                        }
                    }
                    StreamEvent::Close(reason) => {
                        // The stream ended (core's CLOSE, after which the
                        // client forgot its route, or our own): its number
                        // is not the pane's any more, and the next stream,
                        // maybe with the same number on a new connection,
                        // starts a fresh credit window.
                        let _ = shared.take_stream();
                        credit = CreditBatch::default();
                        // A view's pane ends only when its far program has
                        // (D6); anything else is a stream to attach again.
                        let exit = if shared.view.is_some() {
                            finished(&reason).then(|| finished_exit(&reason))
                        } else {
                            close_exit(&shared, &reason)
                        };
                        if let Some(exit) = exit {
                            finish(exit, finished(&reason));
                            return;
                        }
                        if shared.closing.load(Ordering::Acquire) {
                            return;
                        }
                        if let Some(exit) = reattach(&shared, &writer, &mut on_unreachable) {
                            finish(exit, true);
                            return;
                        }
                    }
                    StreamEvent::ConnectionLost => {
                        // Nothing more goes on the old stream: on a new
                        // connection its number can be another pane's
                        // (fork issue 408).
                        let lost = shared.take_stream();
                        credit = CreditBatch::default();
                        #[cfg(test)]
                        test_gate::reached(shared.pane_id, "stream lost");
                        // The connection is still up when the client dropped
                        // only this stream (core sent past its credit):
                        // detach it in core too, even when the pane is
                        // closing, since a shutdown after the take above
                        // found no stream to detach.
                        if let Some((client, channel)) =
                            lost.filter(|(client, _)| !client.is_closed())
                        {
                            detach(&client, channel, &shared.sink);
                        }
                        if shared.closing.load(Ordering::Acquire) {
                            return;
                        }
                        if let Some(exit) = reattach(&shared, &writer, &mut on_unreachable) {
                            finish(exit, true);
                            return;
                        }
                    }
                }
            }
        })
        .map(|_| ())
        .map_err(|err| CoreError::Unavailable(format!("parser thread: {err}")))
}

/// Writes the waiting status record when the gate is open (core-status-mirror
/// D3, D4). A full terminal buffer keeps it for a retry; any other failure
/// drops it, since the next status change sends a fresh one.
fn write_mirrored_status(shared: &Shared, mirror: &mut StatusMirror) {
    let Some(write) = mirror.take_due(Instant::now()) else {
        return;
    };
    let terminal = {
        let mut pinned = lock(&shared.terminal);
        if pinned.is_none() && shared.pid > 0 {
            *pinned = crate::platform::ProcessTerminal::of(shared.pid);
        }
        *pinned
    };
    let Some(terminal) = terminal else {
        debug!(
            pane = shared.pane_id.raw(),
            terminal = %shared.address,
            "no program terminal to mirror agent status into"
        );
        return;
    };
    match terminal.write(&write.encode()) {
        Ok(()) => mirror.written(write),
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
            mirror.busy(write, Instant::now());
        }
        Err(err) => debug!(
            pane = shared.pane_id.raw(),
            terminal = %shared.address,
            err = %err,
            "could not mirror agent status into herdr-core"
        ),
    }
}

/// Why a saved terminal was not attached (core-phase3 D1b).
#[derive(Debug)]
pub(crate) enum ReattachError {
    /// Core answered: it no longer has the terminal, or the program finished.
    Gone(String),
    /// The address is live but labelled for another pane.
    NotOurs(String),
    /// The address is live with the pane's labels but shows another
    /// program than the link saved: another pid or launch label (fork
    /// issue 320). It is never attached, ended or killed.
    Replaced(String),
    /// A pane on a machine (core-phase5 D5): core, with the machine
    /// connected, does not list its terminal, or lists it for another pane
    /// or in no known state. Never final: the pane waits and asks again.
    Missing(String),
    /// Core did not answer.
    Unreachable(CoreError),
}

impl std::fmt::Display for ReattachError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gone(message)
            | Self::NotOurs(message)
            | Self::Replaced(message)
            | Self::Missing(message) => f.write_str(message),
            Self::Unreachable(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ReattachError {}

/// What one try to reach the terminal again found (core-phase3 D1a).
#[derive(Debug, PartialEq, Eq)]
enum ReattachOutcome {
    Reattached,
    /// Core answered and the program is gone: the pane reports this exit.
    Gone(ChildExitReason),
    /// Core did not answer, or answered while the program may still run.
    Unreachable,
    /// The pane closed while it attached; the stream it got is detached.
    Closing,
}

fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis() as u64)
        .unwrap_or(0)
}

/// Reaches the terminal again after its stream ended without an exit (D5).
/// `Some(reason)`: the program is gone, report it. `None`: reattached, or the
/// pane is closing. An unreachable core never ends the pane: after the
/// policy's limit the pane is told, and retries go on (core-phase3 D1a).
fn reattach(
    shared: &Shared,
    writer: &mpsc::Sender<WriteCmd>,
    on_unreachable: &mut UnreachableCallback,
) -> Option<ChildExitReason> {
    let started = Instant::now();
    let mut backoff = Duration::from_millis(50);
    let mut reported = false;
    loop {
        if shared.closing.load(Ordering::Acquire) {
            return None;
        }
        match try_reattach(shared, writer) {
            ReattachOutcome::Reattached => {
                if reported {
                    on_unreachable(None);
                }
                return None;
            }
            ReattachOutcome::Gone(exit) => return Some(exit),
            ReattachOutcome::Closing => return None,
            ReattachOutcome::Unreachable => {}
        }
        let slow = started.elapsed() >= shared.policy.limit;
        if slow && !reported {
            warn!(
                pane = shared.pane_id.raw(),
                session = %shared.session,
                terminal = %shared.address,
                "herdr-core is not answering; the program keeps running and the pane keeps retrying"
            );
            on_unreachable(Some(unix_ms_now()));
            reported = true;
        }
        let pause = if slow {
            shared.policy.slow_retry
        } else {
            backoff
        };
        sleep_unless_closing(shared, pause);
        backoff = (backoff * 2).min(Duration::from_secs(2));
    }
}

fn sleep_unless_closing(shared: &Shared, pause: Duration) {
    let until = Instant::now() + pause;
    while !shared.closing.load(Ordering::Acquire) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

fn try_reattach(shared: &Shared, writer: &mpsc::Sender<WriteCmd>) -> ReattachOutcome {
    let client = {
        let current = shared.client();
        if current.is_closed() {
            match (shared.connector)() {
                Ok(fresh) => {
                    shared.use_client(fresh.clone());
                    fresh
                }
                Err(err) => {
                    debug!(pane = shared.pane_id.raw(), err = %err, "herdr-core reconnect failed; retrying");
                    return ReattachOutcome::Unreachable;
                }
            }
        } else {
            current
        }
    };
    if let Host::Machine(machine) = &shared.host {
        return machine_reattach_check(shared, &client, machine)
            .unwrap_or_else(|| attach_again(shared, &client, writer));
    }
    let answered = match client.call(
        "terminal.get",
        json!({"terminal": shared.address}),
        CALL_TIMEOUT,
    ) {
        // Another program at the pane's address (fork issue 320): the
        // pane's own is not there and cannot come back to it, so the pane
        // is suspended without attaching it, and leaves it running. Its
        // resume still checks that the old program ended (core-phase3 D2).
        Ok(record) if record["state"] == "live" && shared.replaced_by(&record) => {
            return ReattachOutcome::Gone(ChildExitReason::Suspended(
                SuspendCause::TerminalReplaced,
            ))
        }
        Ok(record) if record["state"] == "live" => None,
        Ok(record) => Some(
            exit_reason(&record).unwrap_or(ChildExitReason::Suspended(SuspendCause::TerminalGone)),
        ),
        Err(CoreError::Rpc { kind, .. }) if kind == "not_found" => {
            Some(ChildExitReason::Suspended(SuspendCause::TerminalGone))
        }
        Err(err) => {
            debug!(pane = shared.pane_id.raw(), err = %err, "herdr-core terminal.get failed; retrying");
            return ReattachOutcome::Unreachable;
        }
    };
    if let Some(exit) = answered {
        return match ProgramIdentity::liveness(shared.program, shared.policy.start_token) {
            ProgramLiveness::Gone => ReattachOutcome::Gone(exit),
            ProgramLiveness::Runs | ProgramLiveness::Unknown => {
                debug!(
                    pane = shared.pane_id.raw(),
                    terminal = %shared.address,
                    pid = shared.program.map_or(0, |program| program.pid),
                    "herdr-core says the terminal is gone, but its program may still run; retrying"
                );
                ReattachOutcome::Unreachable
            }
        };
    }
    attach_again(shared, &client, writer)
}

/// For a pane on a machine (core-phase5 D5, positive evidence): `None` when
/// core has its terminal live, so the stream attaches again; `Gone` only for
/// a finished record, whose suspend cause goes up as it is (the server makes
/// the pane wait, then finds the record finished); anything else waits.
fn machine_reattach_check(
    shared: &Shared,
    client: &CoreClient,
    machine: &MachineName,
) -> Option<ReattachOutcome> {
    match client.call(
        "terminal.get",
        json!({"terminal": shared.address}),
        CALL_TIMEOUT,
    ) {
        // A view takes only the far terminal it first attached to: another
        // at the address ends this stream, and the view binds the pane
        // afresh with its input held (security review M3).
        Ok(record) if record["state"] == "live" && view_replaced(shared, &record) => Some(
            ReattachOutcome::Gone(ChildExitReason::Suspended(SuspendCause::TerminalGone)),
        ),
        // Only the pane's own terminal, shown by its launch label, is
        // attached or ended; any other at the address is waited out
        // (security review M2, third read 1).
        Ok(record) if !shared.shows_identity(&record) => {
            debug!(
                pane = shared.pane_id.raw(),
                %machine,
                terminal = %shared.address,
                "the terminal at the pane's address is not labelled for its launch; waiting"
            );
            Some(ReattachOutcome::Unreachable)
        }
        // Its launch with another pid (a far terminal someone set `keep`
        // on, fork issue 320): never attached, waited out as any other
        // record that is not the pane's program (D5).
        Ok(record) if record["state"] == "live" && shared.replaced_by(&record) => {
            Some(ReattachOutcome::Unreachable)
        }
        Ok(record) if record["state"] == "live" => None,
        Ok(record) if finished(&record) => Some(ReattachOutcome::Gone(finished_exit(&record))),
        answer => {
            debug!(
                pane = shared.pane_id.raw(),
                %machine,
                terminal = %shared.address,
                answer = ?answer.err(),
                "herdr-core does not have the pane's terminal live on its machine; waiting for it"
            );
            Some(ReattachOutcome::Unreachable)
        }
    }
}

/// For a view's pane: whether `record` is another terminal than the one it
/// first attached to; if so, marks the pane replaced (review M3).
fn view_replaced(shared: &Shared, record: &Value) -> bool {
    let Some(view) = &shared.view else {
        return false;
    };
    if view.instance.matches(record) {
        return false;
    }
    warn!(
        pane = shared.pane_id.raw(),
        terminal = %shared.address,
        "the far terminal at this address is another program now; the view binds it afresh"
    );
    view.replaced.store(true, Ordering::Release);
    true
}

/// Attaches the pane's stream again, after core said its terminal is live.
/// The stream goes to a staging sink until the attach answer shows the
/// pane's own program: a refused one is detached with everything it sent
/// (a first paint, a CLOSE), so none of another program's output or end
/// reaches the pane's parser, even once its own program attaches later
/// (fork issue 320, review P2).
fn attach_again(
    shared: &Shared,
    client: &CoreClient,
    writer: &mpsc::Sender<WriteCmd>,
) -> ReattachOutcome {
    let (rows, cols) = *lock(&shared.size);
    // herdr tracks its own typing: core reports only other viewers' (fork issue 498).
    let mut params = json!({"terminal": shared.address, "cols": cols, "rows": rows,
        "resumed": true, "untracked_input": true});
    if shared.view.as_ref().is_some_and(|view| view.read_only) {
        params["observe"] = Value::Bool(true);
    }
    // A view keeps the far size its own way (`follow_far_size`).
    if shared.view.is_none() {
        params["size_control"] = Value::Bool(client.size_control());
        params["resize_notifications"] = Value::Bool(true);
    }
    let (staging, staged) = stream_channel();
    match client.attach(params, staging.clone(), CALL_TIMEOUT) {
        Ok(attach) if !shared.shows_identity(&attach["terminal"]) => {
            let channel = attach["channel"].as_u64().unwrap_or(0) as u32;
            detach(client, channel, &staging);
            debug!(pane = shared.pane_id.raw(), terminal = %shared.address, "the attached terminal is not labelled for the pane's launch; detached, retrying");
            ReattachOutcome::Unreachable
        }
        Ok(attach)
            if attach["terminal"].is_object() && view_replaced(shared, &attach["terminal"]) =>
        {
            let channel = attach["channel"].as_u64().unwrap_or(0) as u32;
            detach(client, channel, &staging);
            ReattachOutcome::Gone(ChildExitReason::Suspended(SuspendCause::TerminalGone))
        }
        // Another program took the address between the read and the
        // attach (fork issue 320): detached unread, as after the read.
        Ok(attach) if attach["terminal"].is_object() && shared.replaced_by(&attach["terminal"]) => {
            let channel = attach["channel"].as_u64().unwrap_or(0) as u32;
            detach(client, channel, &staging);
            match shared.host {
                Host::Local => ReattachOutcome::Gone(ChildExitReason::Suspended(
                    SuspendCause::TerminalReplaced,
                )),
                Host::Machine(_) => ReattachOutcome::Unreachable,
            }
        }
        Ok(attach) => {
            let channel = attach["channel"].as_u64().unwrap_or(0) as u32;
            // Before the stream's frames reach the parser: its first RESIZE
            // comes right after the answer (fork issue 523). The core may be
            // another build than the last attach's.
            if shared.view.is_none() {
                let sizes = StreamSizes::answered(&attach);
                shared.in_band_size.store(sizes.in_band, Ordering::Release);
                shared.size_control.store(sizes.control, Ordering::Release);
            }
            client.adopt_stream(channel, &staged, &shared.sink);
            shared.replaced.store(false, Ordering::Release);
            // A shutdown while the attach was in flight found no stream to
            // detach: this one is detached here, or core keeps it attached.
            if !shared.attached_on(client, channel) {
                detach(client, channel, &shared.sink);
                return ReattachOutcome::Closing;
            }
            // The writer sends a size the pane took while the attach was in
            // flight, after any resize it took before (`WriteCmd::Attached`).
            let _ = writer.blocking_send(WriteCmd::Attached { size: (rows, cols) });
            debug!(pane = shared.pane_id.raw(), terminal = %shared.address, "herdr-core stream reattached");
            ReattachOutcome::Reattached
        }
        Err(err) => {
            debug!(pane = shared.pane_id.raw(), err = %err, "herdr-core reattach failed; retrying");
            ReattachOutcome::Unreachable
        }
    }
}

/// Points where a test holds a pane's thread (its writer or parser) until
/// the test lets it go, to order it against another thread.
#[cfg(test)]
mod test_gate {
    use std::sync::mpsc as std_mpsc;
    use std::sync::Mutex;
    use std::time::Duration;

    use crate::layout::PaneId;

    struct Gate {
        pane: PaneId,
        point: String,
        reached: std_mpsc::Sender<()>,
        go: std_mpsc::Receiver<()>,
    }

    static GATES: Mutex<Vec<Gate>> = Mutex::new(Vec::new());

    /// The next time a thread of pane `pane` reaches `point`, it says so
    /// on the first channel and waits for the second.
    pub(super) fn hold(
        pane: PaneId,
        point: &str,
    ) -> (std_mpsc::Receiver<()>, std_mpsc::Sender<()>) {
        let (reached, reached_rx) = std_mpsc::channel();
        let (go_tx, go) = std_mpsc::channel();
        super::lock(&GATES).push(Gate {
            pane,
            point: point.to_string(),
            reached,
            go,
        });
        (reached_rx, go_tx)
    }

    /// Waits at `point` when a test holds pane `pane` there.
    pub(super) fn reached(pane: PaneId, point: &str) {
        let gate = {
            let mut gates = super::lock(&GATES);
            let Some(at) = gates
                .iter()
                .position(|gate| gate.pane == pane && gate.point == point)
            else {
                return;
            };
            gates.remove(at)
        };
        let _ = gate.reached.send(());
        // A test that never lets the thread go has lost its order: the
        // thread stops here, so the test fails instead of passing out of
        // order.
        if gate.go.recv_timeout(Duration::from_secs(10)).is_err() {
            panic!(
                "a test held pane {} at {point:?} and never let it go",
                pane.raw()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::runtime_io::GuardedEndRefusal;

    // V1 (core-phase3 D1): the program's own end and a person's kill end the
    // pane; a runtime that ended the program suspends it, by cause.
    #[test]
    fn exit_reasons_map_as_core_phase3_d1() {
        let case = |v: Value| exit_reason(&v);
        assert_eq!(
            case(json!({"reason": "exited", "exit_code": 3, "signal": null})),
            Some(ChildExitReason::Exited)
        );
        assert_eq!(
            case(json!({"reason": "exited", "exit_code": null, "signal": 9})),
            Some(ChildExitReason::Interrupted)
        );
        assert_eq!(
            case(json!({"reason": "killed", "exit_code": null, "signal": 15})),
            Some(ChildExitReason::Interrupted)
        );
        assert_eq!(
            case(json!({"reason": "killed", "exit_code": null, "signal": null})),
            Some(ChildExitReason::Exited),
            "a close, `hc kill` or a phone close ends the pane"
        );
        for (reason, cause) in [
            ("holder_lost", SuspendCause::HolderLost),
            ("host_shutdown", SuspendCause::HostShutdown),
            ("server_stop", SuspendCause::CoreStopped),
            ("stopped_by_restart", SuspendCause::StoppedByRestart),
        ] {
            assert_eq!(
                case(json!({"reason": reason})),
                Some(ChildExitReason::Suspended(cause)),
                "{reason}"
            );
        }
        assert_eq!(case(json!({})), None, "an empty CLOSE is our own detach");
        assert_eq!(case(Value::Null), None);
    }

    #[test]
    fn credit_goes_back_in_batches_and_a_new_channel_starts_fresh() {
        let mut credit = CreditBatch::default();
        assert_eq!(credit.consumed(0, CREDIT_BATCH), None, "no stream");
        assert_eq!(credit.consumed(1, 100), None);
        assert_eq!(credit.consumed(1, CREDIT_BATCH - 101), None);
        assert_eq!(credit.consumed(1, 1), Some(CREDIT_BATCH));
        assert_eq!(credit.consumed(1, 10), None);
        // A reattach: the new stream's window is fresh; the old debt is gone.
        assert_eq!(credit.consumed(2, CREDIT_BATCH - 1), None);
        assert_eq!(credit.consumed(2, 2), Some(CREDIT_BATCH + 1));
        // One chunk larger than a batch is credited whole, at once.
        assert_eq!(credit.consumed(2, 3 * CREDIT_BATCH), Some(3 * CREDIT_BATCH));
    }

    use super::super::fake::{FakeCore, FAKE_CORE_PID};

    /// One connection per fake core: every connector call reuses it.
    fn connector_to(core: &FakeCore) -> Connector {
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        Arc::new(move || Ok(client.clone()))
    }

    fn labels(pane: &str) -> serde_json::Map<String, Value> {
        let mut labels = serde_json::Map::new();
        labels.insert("herdr.session".into(), json!("herdr-test"));
        labels.insert("herdr.pane_id".into(), json!(pane));
        labels
    }

    fn target(address: &str, pane: &str) -> CoreReattach {
        CoreReattach {
            pane_id: PaneId::from_raw(3),
            session: "herdr-test".into(),
            address: address.into(),
            labels: labels(pane),
            launch: None,
            pid: 0,
            rows: 24,
            cols: 80,
        }
    }

    /// A saved link to `address` on a machine, for the run `launch`.
    fn machine_target(address: &str, pane: &str, launch: &str) -> CoreReattach {
        CoreReattach {
            launch: Some(launch.into()),
            ..target(address, pane)
        }
    }

    /// The labels the fake core's pane `pane` on a machine carries, for the
    /// run `launch`: the owner value, the pane and the launch.
    fn owned(pane: &str, launch: &str) -> serde_json::Map<String, Value> {
        let mut labels = labels(pane);
        machine_owner_label(&mut labels, "fake");
        labels.insert(LAUNCH_LABEL.into(), json!(launch));
        labels
    }

    #[test]
    fn a_reattach_attaches_to_its_own_live_terminal_and_types_nothing() {
        let core = FakeCore::start_with(|config| config.first_paint = b"the screen".to_vec());
        core.add_terminal(
            json!({"address": "t7", "pid": FAKE_CORE_PID, "state": "live",
                                  "labels": labels("w1-p2")}),
        );
        let pid = AtomicU32::new(0);
        let started = StartedCore::reattach(target("t7", "w1-p2"), &pid, connector_to(&core))
            .expect("reattach");

        assert_eq!(
            pid.load(Ordering::Acquire),
            FAKE_CORE_PID,
            "the running program's pid"
        );
        // A link saved without its run also lists the pane's terminals
        // (fork issue 320): this one is the only one labelled for it.
        assert_eq!(
            core.methods(),
            ["terminal.get", "terminal.list", "terminal.attach"]
        );
        let attach = &core.requests()[2]["params"];
        assert_eq!(attach["terminal"], "t7");
        assert!(
            attach["history"].as_u64().is_some(),
            "a new server's pane starts empty, so it asks for the scrollback: {attach}"
        );
        assert_eq!(
            started
                .events_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap(),
            StreamEvent::Data(b"the screen".to_vec()),
            "the first paint repaints the pane"
        );
        // Roundtable R6: nothing goes into the running program. Every frame
        // the client sent is a channel-0 request; none is stream input.
        assert!(
            core.received().iter().all(|frame| frame.channel == 0),
            "{:?}",
            core.received()
        );
    }

    #[test]
    fn a_shut_down_pane_ends_its_threads_without_waiting_for_cores_close() {
        // The fake core never answers a detach with CLOSE.
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let (pane_alive, pane_gone) = std_mpsc::channel::<()>();
        let connector: Connector = Arc::new(move || {
            let _held = &pane_alive;
            Ok(client.clone())
        });
        let (parser_alive, parser_gone) = std_mpsc::channel::<()>();
        let on_read: ReadCallback = Box::new(move |_: &[u8]| {
            let _held = &parser_alive;
            PtyReadResult {
                terminal_responses: Vec::new(),
            }
        });
        let spawn = CoreSpawn {
            pane_id: PaneId::from_raw(4),
            session: "herdr-test".into(),
            on: None,
            argv: vec!["sh".into()],
            cwd: None,
            env: serde_json::Map::new(),
            labels: labels("w1-p4"),
            rows: 24,
            cols: 80,
        };
        let pid = AtomicU32::new(0);
        let pane = StartedCore::start(spawn, &pid, connector)
            .expect("start")
            .into_pane(
                on_read,
                Box::new(|_| {}),
                Box::new(|_| {}),
                Arc::new(AtomicBool::new(false)),
            )
            .expect("pane");

        pane.shutdown();
        assert_eq!(
            parser_gone.recv_timeout(Duration::from_secs(5)),
            Err(std_mpsc::RecvTimeoutError::Disconnected),
            "the parser ended"
        );
        assert!(
            matches!(
                pane.try_send_bytes(Bytes::from_static(b"x")),
                Err(mpsc::error::TrySendError::Closed(_))
            ),
            "input after shutdown is refused"
        );
        drop(pane);
        assert_eq!(
            pane_gone.recv_timeout(Duration::from_secs(5)),
            Err(std_mpsc::RecvTimeoutError::Disconnected),
            "no thread still holds the pane"
        );
    }

    #[test]
    fn a_reattach_refuses_a_terminal_that_is_not_the_panes_and_leaves_it_alone() {
        let cases = [
            (
                "another pane's program",
                json!({"address": "t7", "pid": FAKE_CORE_PID, "state": "live", "labels": labels("w1-p9")}),
                "t7",
            ),
            (
                "a finished program",
                json!({"address": "t7", "pid": FAKE_CORE_PID, "state": "finished", "labels": labels("w1-p2")}),
                "t7",
            ),
            (
                "another session's program",
                json!({"address": "t7", "pid": FAKE_CORE_PID, "state": "live",
                       "labels": {"herdr.session": "herdr", "herdr.pane_id": "w1-p2"}}),
                "t7",
            ),
            ("a terminal core no longer has", json!({}), "t404"),
        ];
        for (case, record, address) in cases {
            let core = FakeCore::start();
            if record.get("address").is_some() {
                core.add_terminal(record);
            }
            let pid = AtomicU32::new(0);
            let result = StartedCore::reattach(target(address, "w1-p2"), &pid, connector_to(&core));
            assert!(result.is_err(), "{case}: refused");
            assert_eq!(pid.load(Ordering::Acquire), 0, "{case}: no pid published");
            assert_eq!(
                core.methods(),
                ["terminal.get"],
                "{case}: never attached, never killed"
            );
        }
    }

    /// A started pane on `core` whose exits and unreachable reports arrive
    /// on the returned channels.
    fn pane_on(
        connector: Connector,
        policy: ReattachPolicy,
    ) -> (
        CorePaneIo,
        std_mpsc::Receiver<ChildExitReason>,
        std_mpsc::Receiver<Option<u64>>,
    ) {
        let (exit_tx, exit_rx) = std_mpsc::channel();
        let (unreachable_tx, unreachable_rx) = std_mpsc::channel();
        let spawn = CoreSpawn {
            pane_id: PaneId::from_raw(6),
            session: "herdr-test".into(),
            on: None,
            argv: vec!["sh".into()],
            cwd: None,
            env: serde_json::Map::new(),
            labels: labels("w1-p6"),
            rows: 24,
            cols: 80,
        };
        let pid = AtomicU32::new(0);
        let pane = StartedCore::start_with(spawn, &pid, connector, policy)
            .expect("start")
            .into_pane(
                Box::new(|_: &[u8]| PtyReadResult {
                    terminal_responses: Vec::new(),
                }),
                Box::new(move |reason| {
                    let _ = exit_tx.send(reason);
                }),
                Box::new(move |since| {
                    let _ = unreachable_tx.send(since);
                }),
                Arc::new(AtomicBool::new(false)),
            )
            .expect("pane");
        (pane, exit_rx, unreachable_rx)
    }

    fn spawn_for(pane: &str) -> CoreSpawn {
        CoreSpawn {
            pane_id: PaneId::from_raw(6),
            session: "herdr-test".into(),
            on: None,
            argv: vec!["sh".into()],
            cwd: None,
            env: serde_json::Map::new(),
            labels: labels(pane),
            rows: 24,
            cols: 80,
        }
    }

    // V26 (core-phase5 F1): a terminal of another host with our launch
    // label is not this launch, and its pid is never taken for the pane's.
    #[test]
    fn the_launch_recovery_keeps_the_launchs_own_host() {
        let listed = json!({"terminals": [
            {"address": "loop/t1", "pid": FAKE_CORE_PID + 1, "state": "live", "labels": {LAUNCH_LABEL: "abc"}},
            {"address": "t1", "pid": FAKE_CORE_PID + 2, "state": "live", "labels": {LAUNCH_LABEL: "abc"}},
            {"address": "t2", "pid": FAKE_CORE_PID + 3, "state": "live", "labels": {LAUNCH_LABEL: "other"}},
        ]});
        let here = launched_on(&listed, "abc", None);
        assert_eq!(here.len(), 1);
        assert_eq!(here[0]["address"], "t1");
        let machine = MachineName::parse("loop").expect("name");
        let there = launched_on(&listed, "abc", Some(&machine));
        assert_eq!(there.len(), 1);
        assert_eq!(there[0]["address"], "loop/t1");
        let only_far = json!({"terminals": [
            {"address": "loop/t1", "pid": FAKE_CORE_PID + 1, "state": "live", "labels": {LAUNCH_LABEL: "abc"}},
        ]});
        assert!(launched_on(&only_far, "abc", None).is_empty());
    }

    // V26, V10's other side: the far herdr's own pane carries our plain
    // labels, not the owner value, so it is never attached or killed; and
    // it is not final for our pane either, which waits (N2).
    #[test]
    fn a_reattach_refuses_a_machines_terminal_without_the_owner_label() {
        let core = FakeCore::start();
        core.add_terminal(json!({"address": "loop/t1", "pid": 777, "state": "live",
                                  "labels": labels("w1-p2")}));
        core.set_machine("loop", "connected");
        let pid = AtomicU32::new(0);
        let refused = StartedCore::reattach(
            machine_target("loop/t1", "w1-p2", "L1"),
            &pid,
            connector_to(&core),
        );
        assert!(
            matches!(refused, Err(ReattachError::Missing(_))),
            "{:?}",
            refused.err()
        );
        assert_eq!(pid.load(Ordering::Acquire), 0, "no far pid");
        assert_eq!(
            core.methods(),
            ["terminal.get", "machine.list"],
            "never attached, never killed"
        );
    }

    fn machine_spawn(pane: &str) -> CoreSpawn {
        CoreSpawn {
            on: Some(MachineName::parse("loop").expect("name")),
            ..spawn_for(pane)
        }
    }

    fn ignore_pane(started: StartedCore) -> CorePaneIo {
        started
            .into_pane(
                Box::new(|_: &[u8]| PtyReadResult {
                    terminal_responses: Vec::new(),
                }),
                Box::new(|_| {}),
                Box::new(|_| {}),
                Arc::new(AtomicBool::new(false)),
            )
            .expect("pane")
    }

    // V9 (D5): a pane on a machine runs there under the owner label, and
    // no pid fact of this Mac is taken from it.
    #[test]
    fn a_machine_pane_runs_on_the_machine_under_the_owner_label_with_no_pid() {
        let core = FakeCore::start();
        let pid = AtomicU32::new(0);
        let pane = ignore_pane(
            StartedCore::start(machine_spawn("w1-p6"), &pid, connector_to(&core)).expect("start"),
        );
        let run = core
            .requests()
            .into_iter()
            .find(|request| request["method"] == "terminal.run")
            .expect("run");
        assert_eq!(run["params"]["on"], "loop");
        let session = labels("w1-p6")["herdr.session"].clone();
        assert_eq!(
            run["params"]["labels"]["herdr.session"],
            format!("{}@fake", session.as_str().expect("label"))
        );
        assert_eq!(run["params"]["labels"]["herdr.pane_id"], "w1-p6");
        assert_eq!(
            pid.load(Ordering::Acquire),
            0,
            "the far pid is not published"
        );
        assert_eq!(pane.machine().map(MachineName::as_str), Some("loop"));
        assert_eq!(pane.link().address, "loop/t1");
        assert_eq!(pane.link().program, None, "no local program identity");
        pane.shutdown();
    }

    // V12 (D5): close of a pane on a machine is `terminal.kill` only: no
    // `server.status` for a sweep guard, no local signal.
    #[test]
    fn closing_a_machine_pane_is_a_kill_only() {
        let core = FakeCore::start();
        let pid = AtomicU32::new(0);
        let pane = ignore_pane(
            StartedCore::start(machine_spawn("w1-p6"), &pid, connector_to(&core)).expect("start"),
        );
        pane.shutdown();
        let before = core.methods().len();
        super::super::terminate_session(&pane, PaneId::from_raw(6), 0, None);
        assert_eq!(
            core.methods()[before..],
            ["terminal.get", "terminal.kill"],
            "the launch label is checked, then the terminal killed"
        );
        let kill = core.requests().pop().expect("kill");
        assert_eq!(kill["params"]["terminal"], "loop/t1");
    }

    // D5: a pane on a machine attaches again by its address when its
    // terminal carries the owner label.
    #[test]
    fn a_machine_pane_reattaches_by_address_with_the_owner_label() {
        let core = FakeCore::start();
        core.add_terminal(json!({"address": "loop/t3", "pid": 777, "state": "live",
                                  "labels": owned("w1-p2", "L1")}));
        let pid = AtomicU32::new(0);
        let pane = ignore_pane(
            StartedCore::reattach(
                machine_target("loop/t3", "w1-p2", "L1"),
                &pid,
                connector_to(&core),
            )
            .expect("attached"),
        );
        assert_eq!(pane.link().launch.as_deref(), Some("L1"), "saved again");
        assert_eq!(pid.load(Ordering::Acquire), 0, "no far pid");
        assert_eq!(pane.machine().map(MachineName::as_str), Some("loop"));
        assert_eq!(core.methods(), ["terminal.get", "terminal.attach"]);
        pane.shutdown();
    }

    // N2 (D5, P5, positive evidence): core leaves out the terminals of a
    // machine it has not linked (yet), and may list the machine connected
    // before it has them, so `not_found` is never final: the pane waits,
    // its terminal missing while the machine is connected. Only a finished
    // record with the pane's labels ends it.
    #[test]
    fn only_a_finished_record_ends_a_machine_pane_at_reattach() {
        let core = FakeCore::start();
        core.forget_terminal("loop/t3");
        let pid = AtomicU32::new(0);
        let answer = |core: &FakeCore| {
            StartedCore::reattach(
                machine_target("loop/t3", "w1-p2", "L1"),
                &pid,
                connector_to(core),
            )
            .err()
            .map(|err| format!("{err:?}"))
            .unwrap_or_default()
        };
        for state in [None, Some("connecting"), Some("unreachable")] {
            if let Some(state) = state {
                core.set_machine("loop", state);
            }
            assert!(answer(&core).starts_with("Unreachable"), "{state:?}");
        }
        core.set_machine("loop", "connected");
        assert!(
            answer(&core).starts_with("Missing"),
            "connected, not listed"
        );
        core.add_terminal(json!({"address": "loop/t3", "state": "finished",
                                  "reason": "exited", "labels": labels("w1-p2")}));
        assert!(
            answer(&core).starts_with("Missing"),
            "a finished record of another pane is not ours"
        );
        core.add_terminal(json!({"address": "loop/t3", "state": "finished",
                                  "reason": "exited", "labels": owned("w1-p2", "L0")}));
        assert!(
            answer(&core).starts_with("Missing"),
            "a finished record of another launch at the address is not ours"
        );
        core.add_terminal(json!({"address": "loop/t3", "state": "finished",
                                  "reason": "exited", "labels": owned("w1-p2", "L1")}));
        assert!(answer(&core).starts_with("Gone"), "finished: its end");
        assert!(
            !core.methods().iter().any(|method| {
                method == "terminal.attach" || method == "terminal.run" || method == "terminal.kill"
            }),
            "{:?}",
            core.methods()
        );
    }

    /// A pane on machine `on`, started on `core`, with its exits.
    fn machine_pane_on(
        core: &FakeCore,
        on: &str,
    ) -> (CorePaneIo, std_mpsc::Receiver<ChildExitReason>) {
        let (exit_tx, exit_rx) = std_mpsc::channel();
        let mut spawn = machine_spawn("w1-p6");
        spawn.on = Some(MachineName::parse(on).expect("name"));
        let pid = AtomicU32::new(0);
        let pane = StartedCore::start_with(
            spawn,
            &pid,
            connector_to(core),
            short_policy(|_| crate::platform::ProcessStart::table(None)),
        )
        .expect("start")
        .into_pane(
            Box::new(|_: &[u8]| PtyReadResult {
                terminal_responses: Vec::new(),
            }),
            Box::new(move |reason| {
                let _ = exit_tx.send(reason);
            }),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        (pane, exit_rx)
    }

    // C6 (D5): a stop of this Mac's core ends the pane's stream with a
    // suspend cause; for a pane on a machine it goes up as it is, so the
    // server makes the pane wait for its machine instead of ending it.
    #[test]
    fn a_suspend_cause_on_a_machine_pane_stream_goes_up_as_it_is() {
        let core = FakeCore::start();
        let (pane, exits) = machine_pane_on(&core, "loop");
        core.close_stream(1, br#"{"reason": "server_stop"}"#);
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Suspended(SuspendCause::CoreStopped))
        );
        pane.shutdown();
    }

    // N2 (D5, P5): a live pane on a machine whose stream dropped and whose
    // terminal core does not list keeps retrying, with the machine away or
    // connected; it ends only once core reports its record finished, and
    // then nothing is sent to kill it.
    #[test]
    fn a_dropped_machine_pane_ends_only_on_a_finished_record() {
        let core = FakeCore::start();
        let (pane, exits) = machine_pane_on(&core, "loop");
        core.forget_terminal("loop/t1");
        core.set_machine("loop", "connecting");
        drop_stream(&core);
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None, "waits for loop");
        core.set_machine("loop", "connected");
        assert_eq!(
            exits.recv_timeout(NO_EXIT).ok(),
            None,
            "connected and not listed: still not final"
        );
        let launch = pane.link().launch.expect("a machine pane saves its launch");
        core.add_terminal(json!({"address": "loop/t1", "state": "finished",
                                  "reason": "exited", "exit_code": 0,
                                  "labels": owned("w1-p6", &launch)}));
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Exited),
            "finished: it ends, and is never started again"
        );
        pane.shutdown();
        super::super::terminate_session(&pane, PaneId::from_raw(6), 0, None);
        assert!(
            !core
                .methods()
                .iter()
                .any(|method| method == "terminal.kill"),
            "{:?}",
            core.methods()
        );
    }

    fn attaches(core: &FakeCore) -> usize {
        core.methods()
            .iter()
            .filter(|method| *method == "terminal.attach")
            .count()
    }

    fn wait_for(what: &str, done: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < until, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    // Fork issue 317, M1: a guarded close's check and kill go on one
    // connection, one call after the other. A check that names another
    // program kills nothing. Here core drops the connection on the kill,
    // before its answer (a core that came back may have given the address
    // to another program): the kill is not confirmed, and it is not sent
    // again through the connection the pane reconnects on.
    #[test]
    fn a_guarded_kill_goes_only_through_the_connection_it_checked_on() {
        let core = FakeCore::start_with(|config| config.hang_up_on = vec!["terminal.kill"]);
        let (pane, _exits, _unreachable) = pane_on(reconnecting(&core), ReattachPolicy::default());
        let launch = pane.run().launch.expect("a launch label");
        let check = CoreRunCheck {
            terminal: "t1",
            pid: FAKE_CORE_PID,
            launch: &launch,
        };
        let wrong = CoreRunCheck {
            pid: FAKE_CORE_PID + 1,
            ..check
        };
        assert!(
            pane.kill_checked(wrong, Instant::now() + Duration::from_secs(5))
                .is_err(),
            "another pid"
        );
        assert_eq!(kills(&core), 0, "{:?}", core.methods());

        let before = attaches(&core);
        let outcome = pane
            .kill_checked(check, Instant::now() + Duration::from_secs(5))
            .expect("the program core shows");
        assert!(!outcome.ended(), "{outcome}");
        wait_for("the pane to reattach", || attaches(&core) > before);
        assert_eq!(kills(&core), 1, "not sent again: {:?}", core.methods());
        pane.shutdown();
    }

    // Fork issue 321 (internal review of PR 102, M-b): a guarded close ends
    // the program before the pane leaves its layout, and only an end core
    // confirms counts. A kill core confirms sweeps the program's session,
    // and the pane's drop then sends core nothing more; a check that names
    // another program, or a kill that does not take, kills and sweeps
    // nothing, and a plain close of that pane afterwards still ends its
    // program.
    #[test]
    fn a_guarded_close_ends_the_program_before_the_pane_goes() {
        for case in ["ended", "another program", "kill did not take"] {
            let mut own = program_in_its_own_session();
            let own_pid = own.id();
            let core = FakeCore::start_with(|config| {
                config.pid = own_pid;
                config.kill_leaves_live = case == "kill did not take";
            });
            let pid = AtomicU32::new(0);
            let pane = ignore_pane(
                StartedCore::start(spawn_for("w1-p6"), &pid, connector_to(&core)).expect("start"),
            );
            let launch = pane.run().launch.expect("a launch label");
            let check = CoreRunCheck {
                terminal: "t1",
                pid: if case == "another program" {
                    own_pid + 1
                } else {
                    own_pid
                },
                launch: &launch,
            };
            let ended =
                super::super::end_checked_program(&pane, PaneId::from_raw(6), own_pid, None, check);
            match case {
                "ended" => {
                    assert_eq!(ended, Ok(()));
                    assert_eq!(kills(&core), 1, "{:?}", core.methods());
                    let until = Instant::now() + Duration::from_secs(10);
                    while still_runs(&mut own) {
                        assert!(Instant::now() < until, "the sweep never reached it");
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    let calls = core.methods().len();
                    pane.shutdown();
                    super::super::terminate_session(&pane, PaneId::from_raw(6), own_pid, None);
                    assert_eq!(
                        core.methods().len(),
                        calls,
                        "the drop asks nothing again: {:?}",
                        core.methods()
                    );
                }
                "another program" => {
                    assert!(
                        matches!(ended, Err(GuardedEndRefusal::Mismatch(_))),
                        "{ended:?}"
                    );
                    assert_eq!(kills(&core), 0, "{:?}", core.methods());
                    assert!(still_runs(&mut own), "not swept");
                }
                _ => {
                    assert!(
                        matches!(ended, Err(GuardedEndRefusal::NotEnded(_))),
                        "{ended:?}"
                    );
                    assert_eq!(kills(&core), 1, "{:?}", core.methods());
                    assert!(still_runs(&mut own), "not swept");
                }
            }
            if case != "ended" {
                pane.shutdown();
                super::super::terminate_session(&pane, PaneId::from_raw(6), own_pid, None);
                assert_eq!(
                    kills(&core),
                    if case == "another program" { 1 } else { 2 },
                    "a plain close still ends it: {:?}",
                    core.methods()
                );
            }
            end(own);
        }
    }

    // Fork issue 321 (security's read of PR 102, item 1; internal review
    // M-c): a guarded close's status read, check and kill share one
    // deadline, not 5 s each. Core here answers the status read and the
    // check 3 s late each: with a timeout per call both would answer and
    // the kill go after 6 s; with one deadline the check gets no answer in
    // time, the close is refused within the deadline, and nothing is killed
    // or swept.
    #[test]
    fn a_guarded_close_takes_one_deadline_for_all_its_calls() {
        let mut own = program_in_its_own_session();
        let own_pid = own.id();
        let core = FakeCore::start_with(|config| config.pid = own_pid);
        let pid = AtomicU32::new(0);
        let pane = ignore_pane(
            StartedCore::start(spawn_for("w1-p6"), &pid, connector_to(&core)).expect("start"),
        );
        let launch = pane.run().launch.expect("a launch label");
        let check = CoreRunCheck {
            terminal: "t1",
            pid: own_pid,
            launch: &launch,
        };
        core.slow_down(
            vec!["server.status", "terminal.get"],
            Duration::from_secs(3),
        );
        let started = Instant::now();
        let ended =
            super::super::end_checked_program(&pane, PaneId::from_raw(6), own_pid, None, check);
        let took = started.elapsed();
        assert!(
            took < super::super::GUARDED_CLOSE_DEADLINE + Duration::from_millis(700),
            "{took:?}"
        );
        assert!(
            matches!(ended, Err(GuardedEndRefusal::Mismatch(_))),
            "{ended:?}"
        );
        assert_eq!(kills(&core), 0, "{:?}", core.methods());
        assert!(still_runs(&mut own), "not swept");
        pane.shutdown();
        end(own);
    }

    // Fork issue 321 (security's read of PR 102, item 1): a guarded close
    // reads core's answers with the small-reply bound, not the general
    // 16 MiB one. A terminal record over it is no answer: the check
    // refuses, and nothing is killed or swept.
    #[test]
    fn a_guarded_close_reads_only_a_small_terminal_record() {
        let mut own = program_in_its_own_session();
        let own_pid = own.id();
        let core = FakeCore::start_with(|config| config.pid = own_pid);
        let pid = AtomicU32::new(0);
        let pane = ignore_pane(
            StartedCore::start(spawn_for("w1-p6"), &pid, connector_to(&core)).expect("start"),
        );
        let launch = pane.run().launch.expect("a launch label");
        let mut labels = run_labels(&core);
        labels["padding"] = json!("x".repeat(70 * 1024));
        core.add_terminal(json!({"address": "t1", "pid": own_pid, "state": "live",
                                  "labels": labels}));
        let check = CoreRunCheck {
            terminal: "t1",
            pid: own_pid,
            launch: &launch,
        };
        let ended =
            super::super::end_checked_program(&pane, PaneId::from_raw(6), own_pid, None, check);
        assert!(
            matches!(&ended, Err(GuardedEndRefusal::Mismatch(why)) if why.contains("bytes")),
            "{ended:?}"
        );
        assert_eq!(kills(&core), 0, "{:?}", core.methods());
        assert!(still_runs(&mut own), "not swept");
        pane.shutdown();
        end(own);
    }

    // N2 (D5): a machine pane's program that exits closes its stream with
    // the finished record: the pane ends, and its runtime's drop sends no
    // `terminal.kill`, which only a person's close sends.
    #[test]
    fn a_finished_machine_pane_is_never_killed_after_its_end() {
        let core = FakeCore::start();
        let (pane, exits) = machine_pane_on(&core, "loop");
        let launch = pane.link().launch.expect("launch");
        let record = json!({"address": "loop/t1", "state": "finished", "reason": "exited",
                            "exit_code": 0, "labels": owned("w1-p6", &launch)});
        core.close_stream(1, record.to_string().as_bytes());
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Exited)
        );
        assert!(pane.kept_on_drop());
        pane.shutdown();
        super::super::terminate_session(&pane, PaneId::from_raw(6), 0, None);
        assert!(
            !core
                .methods()
                .iter()
                .any(|method| method == "terminal.kill"),
            "{:?}",
            core.methods()
        );
    }

    // N2 (D5): a CLOSE that names an exit without a finished record is not
    // final for a machine pane: it asks core, which has the terminal live,
    // and attaches again.
    #[test]
    fn a_machine_pane_close_without_a_finished_record_asks_again() {
        let core = FakeCore::start();
        let (pane, exits) = machine_pane_on(&core, "loop");
        core.close_stream(1, br#"{"reason": "exited"}"#);
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None, "not ended");
        let attaches = core
            .methods()
            .iter()
            .filter(|method| *method == "terminal.attach")
            .count();
        assert_eq!(attaches, 2, "attached again: {:?}", core.methods());
        pane.shutdown();
    }

    // Security review M2 (Sol C-03): a far core whose state was wiped can
    // give a saved address to another terminal, even one with the pane's
    // owner and pane labels. Without the run's launch label it is never
    // attached; a link saved without a launch attaches to nothing.
    #[test]
    fn a_restored_machine_pane_attaches_only_to_its_launch() {
        let core = FakeCore::start();
        core.set_machine("loop", "connected");
        core.add_terminal(json!({"address": "loop/t3", "pid": 777, "state": "live",
                                  "labels": owned("w1-p2", "other-run")}));
        let pid = AtomicU32::new(0);
        for (case, target) in [
            (
                "another run at the address",
                machine_target("loop/t3", "w1-p2", "L1"),
            ),
            ("no launch saved", target("loop/t3", "w1-p2")),
        ] {
            let refused = StartedCore::reattach(target, &pid, connector_to(&core));
            assert!(
                matches!(refused, Err(ReattachError::Missing(_))),
                "{case}: {:?}",
                refused.err()
            );
        }
        assert!(
            !core
                .methods()
                .iter()
                .any(|method| { method == "terminal.attach" || method == "terminal.kill" }),
            "{:?}",
            core.methods()
        );
        core.add_terminal(json!({"address": "loop/t3", "pid": 777, "state": "live",
                                  "labels": owned("w1-p2", "L1")}));
        let pane = ignore_pane(
            StartedCore::reattach(
                machine_target("loop/t3", "w1-p2", "L1"),
                &pid,
                connector_to(&core),
            )
            .expect("its own run attaches"),
        );
        pane.shutdown();
    }

    // Security review M2 and the third read's finding 1: a live machine
    // pane whose address core gave to another run (here with the pane's
    // own owner and pane labels) does not attach to it again, does not take
    // its finished record for its end, and a person's close does not kill
    // it. Its own run's finished record still ends it.
    #[test]
    fn a_live_machine_pane_never_takes_another_run_at_its_address() {
        let core = FakeCore::start();
        core.set_machine("loop", "connected");
        let (pane, exits) = machine_pane_on(&core, "loop");
        let launch = pane.link().launch.expect("launch");
        let attaches = |core: &FakeCore| {
            core.methods()
                .iter()
                .filter(|method| *method == "terminal.attach")
                .count()
        };
        core.add_terminal(json!({"address": "loop/t1", "state": "live",
                                  "labels": owned("w1-p6", "other-run")}));
        drop_stream(&core);
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None, "waits");
        assert_eq!(attaches(&core), 1, "not attached again");
        let other_end = json!({"address": "loop/t1", "state": "finished",
                               "reason": "exited", "exit_code": 0,
                               "labels": owned("w1-p6", "other-run")});
        core.add_terminal(other_end);
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None, "not its end");
        core.add_terminal(json!({"address": "loop/t1", "state": "live",
                                  "labels": owned("w1-p6", "other-run")}));
        pane.shutdown();
        super::super::terminate_session(&pane, PaneId::from_raw(6), 0, None);
        assert!(
            !core
                .methods()
                .iter()
                .any(|method| method == "terminal.kill"),
            "{:?}",
            core.methods()
        );
        assert!(!pane.kill().ended(), "a kill says the program may run on");

        let (pane, exits) = machine_pane_on(&core, "loop");
        let launch_two = pane.link().launch.expect("launch");
        assert_ne!(launch, launch_two, "every run has its own launch");
        core.add_terminal(json!({"address": "loop/t1", "state": "finished",
                                  "reason": "exited", "exit_code": 0,
                                  "labels": owned("w1-p6", &launch_two)}));
        drop_stream(&core);
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Exited)
        );
        pane.shutdown();
    }

    // Security review M2: a stream CLOSE whose finished record does not
    // show the pane's launch is not its end: the pane asks core again.
    #[test]
    fn a_machine_close_without_the_launch_label_is_not_an_end() {
        let core = FakeCore::start();
        let (pane, exits) = machine_pane_on(&core, "loop");
        core.close_stream(
            1,
            br#"{"address": "loop/t1", "state": "finished", "reason": "exited", "exit_code": 0}"#,
        );
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None, "not ended");
        pane.shutdown();
    }

    // Security review M3 (Sol C-04): a machine stream's `server_stop` is
    // the far core's stop, not this Mac's: the primary is not marked as
    // stopped by a person. This Mac's own terminal still marks it.
    #[test]
    fn a_machine_streams_server_stop_is_not_this_macs_core_stop() {
        let core = FakeCore::start();
        let (exit_tx, exits) = std_mpsc::channel();
        let spawn = CoreSpawn {
            session: super::super::core_session_name(),
            ..machine_spawn("w1-p6")
        };
        let pid = AtomicU32::new(0);
        let pane = StartedCore::start(spawn, &pid, connector_to(&core))
            .expect("start")
            .into_pane(
                Box::new(|_: &[u8]| PtyReadResult {
                    terminal_responses: Vec::new(),
                }),
                Box::new(move |reason| {
                    let _ = exit_tx.send(reason);
                }),
                Box::new(|_| {}),
                Arc::new(AtomicBool::new(false)),
            )
            .expect("pane");
        core.close_stream(1, br#"{"reason": "server_stop"}"#);
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Suspended(SuspendCause::CoreStopped))
        );
        assert!(!super::super::sessions::primary_stopped_by_person());
        pane.shutdown();
    }

    // Third read, finding 6: after a suspend cause the server keeps the
    // program for the wait it starts; the stream end itself keeps nothing,
    // so a person's close that races it still ends the program there.
    #[test]
    fn a_close_racing_a_suspend_cause_still_ends_the_machine_program() {
        let core = FakeCore::start();
        let (pane, exits) = machine_pane_on(&core, "loop");
        core.close_stream(1, br#"{"reason": "server_stop"}"#);
        assert!(exits.recv_timeout(Duration::from_secs(5)).is_ok());
        assert!(!pane.kept_on_drop());
        pane.shutdown();
        super::super::terminate_session(&pane, PaneId::from_raw(6), 0, None);
        assert_eq!(
            core.methods()
                .iter()
                .filter(|method| *method == "terminal.kill")
                .count(),
            1,
            "{:?}",
            core.methods()
        );
    }

    // Security review M5 (Sol C-07): a setup failure of a machine pane
    // kills nothing: a failed attach, or threads that did not start, leave
    // its program running there, detached.
    #[test]
    fn a_machine_pane_setup_failure_kills_nothing() {
        let failing = FakeCore::start_with(|config| config.failing = vec!["terminal.attach"]);
        let pid = AtomicU32::new(0);
        assert!(matches!(
            StartedCore::start(machine_spawn("w1-p6"), &pid, connector_to(&failing)),
            Err(StartFailure::Unknown(_))
        ));
        assert!(
            !failing
                .methods()
                .iter()
                .any(|method| method == "terminal.kill"),
            "{:?}",
            failing.methods()
        );

        let core = FakeCore::start();
        let started =
            StartedCore::start(machine_spawn("w1-p6"), &pid, connector_to(&core)).expect("start");
        abandon_setup(&started.shared);
        assert!(
            !core
                .methods()
                .iter()
                .any(|method| method == "terminal.kill"),
            "{:?}",
            core.methods()
        );
        let local =
            StartedCore::start(spawn_for("w1-p6"), &pid, connector_to(&core)).expect("start here");
        abandon_setup(&local.shared);
        assert_eq!(
            core.methods().last().map(String::as_str),
            Some("terminal.kill"),
            "a program on this Mac is killed as before"
        );
    }

    // C10 (D5): the machine is marked connected only once core attached the
    // pane; a machine's first link starts away, and a failed attach leaves
    // it so.
    #[test]
    fn a_failed_machine_attach_leaves_the_machine_marked_away() {
        let core = FakeCore::start_with(|config| config.failing = vec!["terminal.attach"]);
        let machine = MachineName::parse("attach-fails").expect("name");
        let link = crate::core_machine::panes::link(&machine);
        let mut spawn = machine_spawn("w1-p6");
        spawn.on = Some(machine);
        let pid = AtomicU32::new(0);
        assert!(StartedCore::start(spawn, &pid, connector_to(&core)).is_err());
        assert!(!link.connected());
    }

    // C.3 (D5): input to a pane whose machine is away is not sent.
    #[test]
    fn input_to_a_pane_whose_machine_is_away_is_not_sent() {
        let core = FakeCore::start();
        let pid = AtomicU32::new(0);
        let mut spawn = machine_spawn("w1-p6");
        spawn.on = Some(MachineName::parse("away-test").expect("name"));
        let pane =
            ignore_pane(StartedCore::start(spawn, &pid, connector_to(&core)).expect("start"));
        crate::core_machine::panes::link(&MachineName::parse("away-test").expect("name"))
            .set_connected(false);
        assert!(matches!(
            pane.try_send_bytes(Bytes::from_static(b"x")),
            Err(mpsc::error::TrySendError::Closed(_))
        ));
        assert!(pane
            .queue_user_input_submission(
                Bytes::from_static(b"y"),
                Bytes::from_static(b"\r"),
                Duration::ZERO
            )
            .is_err());
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            core.received()
                .iter()
                .all(|frame| frame.channel == 0 || frame.kind != kind::DATA),
            "{:?}",
            core.received()
        );
        pane.shutdown();
    }

    // #669: a submission with no text is one write after its pause. Core gets
    // no empty frame for the text, and a key typed meanwhile comes after.
    #[test]
    fn a_submission_without_text_sends_one_frame_after_its_pause() {
        let core = FakeCore::start();
        let pid = AtomicU32::new(0);
        let pane = ignore_pane(
            StartedCore::start(spawn_for("w1-p6"), &pid, connector_to(&core)).expect("start"),
        );
        let sent = pane
            .queue_user_input_submission(
                Bytes::new(),
                Bytes::from_static(b"piece"),
                Duration::from_millis(20),
            )
            .expect("queued");
        pane.try_send_bytes(Bytes::from_static(b"key"))
            .expect("queued");
        assert!(matches!(
            sent.recv_timeout(Duration::from_secs(5)),
            Ok(Ok(()))
        ));
        let typed = || -> Vec<Vec<u8>> {
            core.received()
                .into_iter()
                .filter(|frame| frame.channel != 0 && frame.kind == kind::DATA)
                .map(|frame| frame.payload)
                .collect()
        };
        wait_for("the key reached core", || typed().len() >= 2);
        assert_eq!(typed(), vec![b"piece".to_vec(), b"key".to_vec()]);
        pane.shutdown();
    }

    /// A connector that connects anew each time, as the server's does after
    /// a connection drops.
    fn reconnecting(core: &FakeCore) -> Connector {
        let socket = core.socket.clone();
        Arc::new(move || CoreClient::connect(&socket, None))
    }

    fn runs(core: &FakeCore) -> usize {
        core.methods()
            .iter()
            .filter(|method| *method == "terminal.run")
            .count()
    }

    // Fork issue 404: the fake core's pid is no process on any machine, so
    // closing a fake pane lists no session and signals nothing, and the close
    // still ends the program through core as before.
    #[test]
    fn closing_a_fake_core_pane_signals_no_process_outside_the_test() {
        assert!(
            FAKE_CORE_PID > 4_194_304 && FAKE_CORE_PID <= i32::MAX as u32,
            "above every OS's pid_max, yet a well-formed pid_t"
        );
        assert!(!crate::platform::process_exists(FAKE_CORE_PID));
        let core = FakeCore::start();
        let pid = AtomicU32::new(0);
        let pane = ignore_pane(
            StartedCore::start(spawn_for("w1-p6"), &pid, connector_to(&core)).expect("start"),
        );
        let child_pid = pid.load(Ordering::Acquire);
        assert_eq!(child_pid, FAKE_CORE_PID);
        assert!(
            super::super::super::pty::session_pids(child_pid, None).is_empty(),
            "no session of that pid exists to list, so none is signalled"
        );
        let ended = super::super::end_program(&pane, PaneId::from_raw(6), child_pid, None, true);
        assert!(ended.ended(), "the close still succeeds: {ended}");
        assert_eq!(kills(&core), 1, "{:?}", core.methods());
    }

    // Security review M3 (Sol H7): a run whose answer was lost is found by
    // its launch label and attached; it is never run again.
    #[test]
    fn a_lost_run_answer_is_found_by_its_launch_label() {
        let core = FakeCore::start_with(|config| config.lose_run_reply = true);
        let pid = AtomicU32::new(0);
        let started = StartedCore::start(spawn_for("w1-p6"), &pid, reconnecting(&core))
            .expect("the launch reconciled");
        assert_eq!(started.shared.address, "t1");
        assert_eq!(pid.load(Ordering::Acquire), FAKE_CORE_PID);
        assert_eq!(runs(&core), 1, "{:?}", core.methods());
        let run = &core.requests()[0]["params"]["labels"];
        let list = core
            .requests()
            .into_iter()
            .find(|request| request["method"] == "terminal.list")
            .expect("a list by launch");
        assert_eq!(list["params"]["labels"][LAUNCH_LABEL], run[LAUNCH_LABEL]);
        assert_eq!(run[LAUNCH_LABEL].as_str().map(str::len), Some(32));
    }

    // Security review M3 (Sol H7): only a definite failure lets the pane use
    // the PTY.
    #[test]
    fn only_a_definite_failure_allows_the_pty() {
        let not_started = |failure: Result<StartedCore, StartFailure>| {
            matches!(failure, Err(StartFailure::NotStarted(_)))
        };
        let unknown = |failure: Result<StartedCore, StartFailure>| {
            matches!(failure, Err(StartFailure::Unknown(_)))
        };
        let pid = AtomicU32::new(0);
        let start =
            |core: &FakeCore| StartedCore::start(spawn_for("w1-p6"), &pid, reconnecting(core));

        let refused = FakeCore::start_with(|config| config.failing = vec!["terminal.run"]);
        assert!(not_started(start(&refused)), "core refused the run");

        let no_core: Connector = Arc::new(|| Err(CoreError::Unavailable("no core".into())));
        assert!(not_started(StartedCore::start(
            spawn_for("w1-p6"),
            &pid,
            no_core
        )));

        let killed = FakeCore::start_with(|config| config.failing = vec!["terminal.attach"]);
        assert!(not_started(start(&killed)), "core confirmed the kill");

        let lost = FakeCore::start_with(|config| {
            config.lose_run_reply = true;
            config.failing = vec!["terminal.list"];
        });
        assert!(unknown(start(&lost)), "the run's outcome is unknown");

        let unkilled = FakeCore::start_with(|config| {
            config.failing = vec!["terminal.attach", "terminal.kill"];
        });
        assert!(unknown(start(&unkilled)), "the kill was not confirmed");
    }

    fn short_policy(start_token: StartTokenLookup) -> ReattachPolicy {
        ReattachPolicy {
            limit: Duration::from_millis(200),
            slow_retry: Duration::from_millis(50),
            start_token,
        }
    }

    /// Ends the pane's stream the way a dropped stream does, with the
    /// connection still up, so the pane asks core about its terminal again.
    fn drop_stream(core: &FakeCore) {
        core.close_stream(1, b"");
    }

    const NO_EXIT: Duration = Duration::from_millis(600);

    // V3 (D1a): a core that never answers again does not end the pane; after
    // the limit the pane is told, and it keeps retrying.
    #[test]
    fn an_unreachable_core_never_ends_the_pane_and_the_loop_keeps_retrying() {
        static CALLS: AtomicU32 = AtomicU32::new(0);
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let connector: Connector = Arc::new(move || {
            if CALLS.fetch_add(1, Ordering::AcqRel) == 0 {
                Ok(client.clone())
            } else {
                Err(CoreError::Unavailable("socket refused".into()))
            }
        });
        let (pane, exits, unreachable) = pane_on(
            connector,
            short_policy(|pid| {
                crate::platform::ProcessStart::table((pid == FAKE_CORE_PID).then_some(7))
            }),
        );

        core.hang_up();
        let since = unreachable
            .recv_timeout(Duration::from_secs(5))
            .expect("the pane is told core is not answering");
        assert!(since.is_some_and(|since| since > 0), "{since:?}");
        let calls = CALLS.load(Ordering::Acquire);
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None, "never an exit");
        assert!(
            CALLS.load(Ordering::Acquire) > calls,
            "the loop still retries after the limit"
        );
        pane.shutdown();
    }

    static TOKEN_OF_FAKE_CORE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(7);

    fn token_of_fake_core(pid: u32) -> crate::platform::ProcessStart {
        let token = TOKEN_OF_FAKE_CORE.load(Ordering::Acquire);
        crate::platform::ProcessStart::table((pid == FAKE_CORE_PID && token > 0).then_some(token))
    }

    // V3 (D1a): core says `not_found`, the outcome depends on the program
    // recorded at attach: running, reused (another start token) or gone.
    #[test]
    fn not_found_is_gone_only_when_the_recorded_program_is() {
        let core = FakeCore::start();
        let (pane, exits, unreachable) =
            pane_on(connector_to(&core), short_policy(token_of_fake_core));
        assert_eq!(
            pane.link().program,
            Some(ProgramIdentity {
                pid: FAKE_CORE_PID,
                started: 7
            })
        );

        core.forget_terminal("t1");
        drop_stream(&core);
        assert!(
            unreachable
                .recv_timeout(Duration::from_secs(5))
                .ok()
                .flatten()
                .is_some(),
            "running: not answering as far as the pane can tell"
        );
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None, "running: no exit");

        // The pid now belongs to another process.
        TOKEN_OF_FAKE_CORE.store(8, Ordering::Release);
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Suspended(SuspendCause::TerminalGone)),
            "reused pid: gone"
        );
    }

    #[test]
    fn not_found_with_the_program_gone_suspends_the_pane() {
        static ALIVE: AtomicBool = AtomicBool::new(true);
        fn lookup(pid: u32) -> crate::platform::ProcessStart {
            crate::platform::ProcessStart::table(
                (pid == FAKE_CORE_PID && ALIVE.load(Ordering::Acquire)).then_some(7),
            )
        }
        let core = FakeCore::start();
        let (_pane, exits, _unreachable) = pane_on(connector_to(&core), short_policy(lookup));
        ALIVE.store(false, Ordering::Release);
        core.forget_terminal("t1");
        drop_stream(&core);
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Suspended(SuspendCause::TerminalGone))
        );
    }

    // V3 (D1a): core gave no pid, so the program may run: never gone.
    #[test]
    fn not_found_with_no_recorded_pid_is_unreachable() {
        let core = FakeCore::start_with(|config| config.pid = 0);
        let (pane, exits, unreachable) = pane_on(
            connector_to(&core),
            short_policy(|_| crate::platform::ProcessStart::Started(1)),
        );
        assert_eq!(pane.link().program, None);
        core.forget_terminal("t1");
        drop_stream(&core);
        assert!(unreachable
            .recv_timeout(Duration::from_secs(5))
            .ok()
            .flatten()
            .is_some());
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None);
        pane.shutdown();
    }

    // V34 (D1a): with a real process standing in for the program, `not_found`
    // keeps the pane while it runs, and suspends it once it is gone.
    #[test]
    fn not_found_while_a_real_program_runs_waits_for_it_to_end() {
        let mut sleep = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let pid = sleep.id();
        let core = FakeCore::start_with(|config| config.pid = pid);
        let (pane, exits, unreachable) = pane_on(
            connector_to(&core),
            short_policy(crate::platform::process_start),
        );
        assert_eq!(pane.link().program.map(|program| program.pid), Some(pid));
        core.forget_terminal("t1");
        drop_stream(&core);
        assert!(unreachable
            .recv_timeout(Duration::from_secs(5))
            .ok()
            .flatten()
            .is_some());
        assert_eq!(
            exits.recv_timeout(NO_EXIT).ok(),
            None,
            "no suspension while it runs"
        );
        assert_eq!(
            core.methods()
                .iter()
                .filter(|method| *method == "terminal.run")
                .count(),
            1,
            "no second program"
        );

        sleep.kill().expect("kill sleep");
        sleep.wait().expect("reap sleep");
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Suspended(SuspendCause::TerminalGone))
        );
    }

    fn view_pane(core: &FakeCore, machine: &str) -> CorePaneIo {
        let address = format!("{machine}/t1");
        core.add_terminal(
            json!({"address": address, "state": "live", "cols": 100, "rows": 30,
            "labels": {"herdr.session": "herdr", "herdr.pane_id": "w1:p1"}}),
        );
        let size = view_far_size(&connector_to(core), &address).expect("far size");
        assert_eq!(size, (30, 100), "rows and cols from terminal.get");
        ignore_pane(
            StartedCore::view(
                PaneId::from_raw(41),
                "herdr".into(),
                address,
                size,
                connector_to(core),
            )
            .expect("view"),
        )
    }

    fn stream_frames(core: &FakeCore) -> Vec<(u8, Vec<u8>)> {
        core.received()
            .into_iter()
            .filter(|frame| frame.channel != 0)
            .map(|frame| (frame.kind, frame.payload))
            .collect()
    }

    // V14's unit part (core-phase5 D6 Size, R7, R8): a view attaches
    // `resumed` at the far size, types only AUTOMATIC_INPUT, sends a RESIZE
    // only for a far size different from the last one it sent, and never
    // DATA, FOCUS or FACTS; its close is a detach, never `terminal.kill`.
    #[test]
    fn a_view_pane_never_takes_the_far_terminals_size() {
        let core = FakeCore::start();
        let pane = view_pane(&core, "view-size");
        let attach = core
            .requests()
            .into_iter()
            .find(|request| request["method"] == "terminal.attach")
            .expect("attached");
        assert_eq!(attach["params"]["resumed"], true);
        assert_eq!(
            (
                attach["params"]["cols"].as_u64(),
                attach["params"]["rows"].as_u64()
            ),
            (Some(100), Some(30))
        );
        assert!(attach["params"]["observe"].is_null());
        assert_eq!(pane.view_size(), Some((30, 100)));
        assert!(!pane.view_read_only());
        assert_eq!(pane.machine().map(MachineName::as_str), Some("view-size"));

        pane.try_send_bytes(Bytes::from_static(b"k"))
            .expect("typed");
        pane.queue_user_input_submission(
            Bytes::from_static(b"line"),
            Bytes::from_static(b"\r"),
            Duration::ZERO,
        )
        .expect("submitted")
        .recv_timeout(Duration::from_secs(5))
        .expect("answer")
        .expect("sent");
        // A view sends no terminal reply, nor a resize's report (H1).
        pane.write_terminal_response(|| Some(Bytes::from_static(b"\x1b[0n")));
        // The grid's own resizes (its rect, its 2x4 minimum) never reach the
        // wire (item 6 of PR D's second read); only the far size does, and a
        // repeat of the attach size sends nothing.
        pane.resize(
            25,
            90,
            8,
            16,
            vec![Bytes::from_static(b"\x1b[48;25;90;400;720t")],
        );
        pane.resize(2, 4, 8, 16, Vec::new());
        assert!(pane.follow_far_size(30, 100));
        assert!(pane.follow_far_size(25, 90));
        assert!(pane.follow_far_size(25, 90));
        std::thread::sleep(Duration::from_millis(200));
        let frames = stream_frames(&core);
        let kinds: Vec<u8> = frames.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(
            kinds,
            [
                kind::AUTOMATIC_INPUT,
                kind::AUTOMATIC_INPUT,
                kind::AUTOMATIC_INPUT,
                kind::RESIZE
            ],
            "{frames:?}"
        );
        let resize = &frames[3].1;
        assert_eq!(
            (
                u16::from_le_bytes([resize[0], resize[1]]),
                u16::from_le_bytes([resize[2], resize[3]])
            ),
            (90, 25),
            "one RESIZE, of the changed far size"
        );
        assert_eq!(pane.view_size(), Some((25, 90)));

        assert!(!pane.kill().ended(), "a view's close kills nothing");
        pane.shutdown();
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !core
                .methods()
                .iter()
                .any(|method| method == "terminal.kill"),
            "{:?}",
            core.methods()
        );
        assert!(
            pane.kept_on_drop(),
            "dropping a view's pane leaves the far program"
        );
    }

    // M3 (security review): a view's pane is bound to the far terminal it
    // first attached to, by its launch label and pid. After the stream
    // drops, the same terminal is attached again and typing goes on; once
    // the address holds another program (a far core reset reused it), the
    // stream ends instead, the pane says it was replaced, and no input
    // reaches that program.
    #[test]
    fn a_view_reattaches_only_the_far_terminal_it_attached_to() {
        let core = FakeCore::start();
        let address = "view-bound/t1".to_string();
        core.add_terminal(
            json!({"address": address, "state": "live", "cols": 80, "rows": 24,
            "pid": 100, "labels": {"herdr.launch": "launch-1"}}),
        );
        let (exit_tx, exits) = std_mpsc::channel();
        let pane = StartedCore::view(
            PaneId::from_raw(42),
            "herdr".into(),
            address.clone(),
            (24, 80),
            reconnecting(&core),
        )
        .expect("view")
        .into_pane(
            Box::new(|_: &[u8]| PtyReadResult {
                terminal_responses: Vec::new(),
            }),
            Box::new(move |reason| {
                let _ = exit_tx.send(reason);
            }),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        let attaches = |core: &FakeCore| {
            core.methods()
                .iter()
                .filter(|method| *method == "terminal.attach")
                .count()
        };
        // The same terminal: attached again, not replaced.
        drop_stream(&core);
        let deadline = Instant::now() + Duration::from_secs(5);
        while attaches(&core) < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(attaches(&core), 2, "{:?}", core.methods());
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None);
        assert!(!pane.view_replaced());

        // Another program at the address: the stream ends, nothing attaches.
        core.add_terminal(
            json!({"address": address, "state": "live", "cols": 80, "rows": 24,
            "pid": 200, "labels": {"herdr.launch": "launch-2"}}),
        );
        core.close_stream(2, b"");
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Suspended(SuspendCause::TerminalGone))
        );
        assert!(pane.view_replaced());
        assert_eq!(attaches(&core), 2, "the other program is never attached");
        let typed_before = stream_frames(&core)
            .iter()
            .filter(|(kind, _)| *kind == kind::AUTOMATIC_INPUT)
            .count();
        let _ = pane.try_send_bytes(Bytes::from_static(b"stale"));
        std::thread::sleep(Duration::from_millis(100));
        let typed = stream_frames(&core)
            .iter()
            .filter(|(kind, _)| *kind == kind::AUTOMATIC_INPUT)
            .count();
        assert_eq!(typed, typed_before, "no input after the end");
        pane.shutdown();
    }

    // M4 (security review): a far size over the view's grid budget is
    // refused before a grid is built at it (attach) or resized to it (a size
    // event); the pane keeps its last size and sends no RESIZE. A size under
    // the grid's 2x4 minimum is echoed as it is, not as the minimum.
    #[test]
    fn a_far_size_over_the_budget_never_reaches_a_grid_or_the_wire() {
        let core = FakeCore::start();
        for (rows, cols) in [(65_535, 65_535), (1001, 80), (24, 1001), (600, 600)] {
            let address = format!("view-huge/t{rows}x{cols}");
            core.add_terminal(
                json!({"address": address, "state": "live", "cols": cols, "rows": rows}),
            );
            let refused = view_far_size(&connector_to(&core), &address);
            assert!(
                matches!(&refused, Err(CoreError::Rpc { kind, .. }) if kind == "too_large"),
                "{rows}x{cols}: {refused:?}"
            );
        }
        core.add_terminal(
            json!({"address": "view-huge/t1000x300", "state": "live", "cols": 1000, "rows": 300}),
        );
        assert_eq!(
            view_far_size(&connector_to(&core), "view-huge/t1000x300").expect("in budget"),
            (300, 1000)
        );

        let pane = view_pane(&core, "view-budget");
        assert!(!pane.follow_far_size(65_535, 65_535));
        assert!(!pane.follow_far_size(0, 80));
        assert_eq!(pane.view_size(), Some((30, 100)), "the last good size");
        assert!(pane.follow_far_size(1, 1));
        std::thread::sleep(Duration::from_millis(200));
        let resizes: Vec<(u16, u16)> = stream_frames(&core)
            .into_iter()
            .filter(|(kind, _)| *kind == kind::RESIZE)
            .map(|(_, payload)| {
                (
                    u16::from_le_bytes([payload[0], payload[1]]),
                    u16::from_le_bytes([payload[2], payload[3]]),
                )
            })
            .collect();
        assert_eq!(resizes, [(1, 1)], "only the far size, exactly");
        pane.shutdown();
    }

    // H1 (core-phase5 D6): far output a view replays or streams can hold
    // queries (DA, DSR, `?u`, OSC 10/11); the pane's terminal answers them,
    // and the view sends none of those answers to the far program.
    #[test]
    fn a_view_pane_sends_no_reply_to_far_queries() {
        let core = FakeCore::start_with(|config| {
            config.first_paint = b"history\x1b[c\x1b[6n".to_vec();
        });
        let address = "view-replies/t1".to_string();
        core.add_terminal(json!({"address": address, "state": "live", "cols": 80, "rows": 24}));
        let (reads_tx, reads_rx) = std_mpsc::channel();
        let pane = StartedCore::view(
            PaneId::from_raw(42),
            "herdr".into(),
            address,
            (24, 80),
            connector_to(&core),
        )
        .expect("view")
        .into_pane(
            Box::new(move |bytes: &[u8]| {
                let _ = reads_tx.send(bytes.to_vec());
                PtyReadResult {
                    terminal_responses: vec![
                        Bytes::from_static(b"\x1b[?62;22c"),
                        Bytes::from_static(b"\x1b[1;1R"),
                    ],
                }
            }),
            Box::new(|_| {}),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        reads_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the replayed history was read");
        pane.try_send_bytes(Bytes::from_static(b"k"))
            .expect("typed");
        std::thread::sleep(Duration::from_millis(200));
        let typed: Vec<Vec<u8>> = stream_frames(&core)
            .into_iter()
            .filter(|(kind, _)| *kind == kind::AUTOMATIC_INPUT || *kind == kind::DATA)
            .map(|(_, payload)| payload)
            .collect();
        assert_eq!(typed, [b"k".to_vec()], "only the person's key");
        pane.shutdown();
    }

    // D6 Size: a path that takes no AUTOMATIC_INPUT makes the view read-only
    // (observe), never a DATA typist.
    #[test]
    fn a_view_without_automatic_input_watches_only() {
        let core = FakeCore::start_with(|config| {
            config.features = vec!["framed", "attach", "events", "status"];
        });
        let pane = view_pane(&core, "view-observe");
        let attaches: Vec<Value> = core
            .requests()
            .into_iter()
            .filter(|request| request["method"] == "terminal.attach")
            .collect();
        assert_eq!(attaches.len(), 2);
        assert_eq!(attaches[1]["params"]["observe"], true);
        assert!(pane.view_read_only());
        assert!(pane.try_send_bytes(Bytes::from_static(b"k")).is_err());
        assert!(pane
            .queue_user_input_submission(
                Bytes::from_static(b"x"),
                Bytes::from_static(b"\r"),
                Duration::ZERO
            )
            .expect("queued")
            .recv_timeout(Duration::from_secs(5))
            .expect("answer")
            .is_err());
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            stream_frames(&core)
                .iter()
                .all(|(kind, _)| *kind == super::kind::CLOSE),
            "only the first attach's detach: {:?}",
            stream_frames(&core)
        );
        pane.shutdown();
    }

    /// A `sleep` in a session of its own, standing in for a program core
    /// runs, so a close-path sweep by its pid reaches it and nothing else.
    fn program_in_its_own_session() -> std::process::Child {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("sleep");
        command.arg("60");
        // SAFETY: setsid is async-signal-safe and touches no parent state.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        command.spawn().expect("spawn sleep")
    }

    fn still_runs(program: &mut std::process::Child) -> bool {
        program.try_wait().expect("wait").is_none()
    }

    fn end(mut program: std::process::Child) {
        let _ = program.kill();
        let _ = program.wait();
    }

    /// The labels core put on the pane's run, launch label included.
    fn run_labels(core: &FakeCore) -> Value {
        core.requests()
            .into_iter()
            .find(|request| request["method"] == "terminal.run")
            .expect("a run")["params"]["labels"]
            .clone()
    }

    fn kills(core: &FakeCore) -> usize {
        core.methods()
            .iter()
            .filter(|method| *method == "terminal.kill")
            .count()
    }

    // Fork issue 320: after core's connection drops, the address holds
    // another program with the pane's labels (a terminal someone set `keep`
    // on gets a new pid there; a wiped core gives `t1` again). The pane does
    // not attach to it: none of its output reaches the pane (so detection
    // never reads it as the pane's agent), none of the pane's input reaches
    // it, and the pane ends suspended for the server to resume in place. A
    // plain close afterwards kills nothing, and the pane's pid, its own
    // program's, is not swept.
    #[test]
    fn a_reattach_takes_no_other_program_at_the_panes_address() {
        let mut own = program_in_its_own_session();
        let mut other = program_in_its_own_session();
        let own_pid = own.id();
        let core = FakeCore::start_with(|config| {
            config.pid = own_pid;
            config.first_paint = b"own screen".to_vec();
        });
        let read = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&read);
        let (exit_tx, exits) = std_mpsc::channel();
        let pid = AtomicU32::new(0);
        let pane = StartedCore::start_with(
            spawn_for("w1-p6"),
            &pid,
            reconnecting(&core),
            short_policy(crate::platform::process_start),
        )
        .expect("start")
        .into_pane(
            Box::new(move |bytes: &[u8]| {
                lock(&seen).extend_from_slice(bytes);
                PtyReadResult {
                    terminal_responses: Vec::new(),
                }
            }),
            Box::new(move |reason| {
                let _ = exit_tx.send(reason);
            }),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        wait_for("the first paint", || lock(&read).len() == 10);
        core.add_terminal(json!({"address": "t1", "pid": other.id(), "state": "live",
                                  "labels": run_labels(&core)}));
        core.hang_up();
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Suspended(SuspendCause::TerminalReplaced)),
            "{:?}",
            core.methods()
        );
        assert_eq!(attaches(&core), 1, "never attached: {:?}", core.methods());
        assert_eq!(lock(&read).as_slice(), b"own screen", "none of its output");
        assert!(pane.replaced());
        assert!(pane.try_send_bytes(Bytes::from_static(b"x")).is_err());
        assert!(pane
            .queue_user_input_submission(
                Bytes::from_static(b"ls"),
                Bytes::from_static(b"\r"),
                Duration::ZERO
            )
            .is_err());
        assert!(
            core.received()
                .iter()
                .all(|frame| frame.channel == 0 || frame.kind != kind::DATA),
            "no input sent: {:?}",
            core.received()
        );

        pane.shutdown();
        super::super::terminate_session(&pane, PaneId::from_raw(6), own_pid, None);
        assert_eq!(kills(&core), 0, "{:?}", core.methods());
        assert!(still_runs(&mut own), "the pane's stale pid was not swept");
        assert!(still_runs(&mut other), "the other program runs on");
        end(own);
        end(other);
    }

    // Fork issue 320: a plain close (`pane.close`, `prefix x`) reads the
    // pane's terminal first. Another program there than the pane attached
    // to (here a `keep` terminal's new program, its stream never ended) is
    // not killed, and the pane's own pid is not swept; the pane's own
    // program is killed and swept as before.
    #[test]
    fn a_plain_close_kills_and_sweeps_only_the_panes_own_program() {
        for replaced in [true, false] {
            let mut own = program_in_its_own_session();
            let mut other = program_in_its_own_session();
            let own_pid = own.id();
            let core = FakeCore::start_with(|config| config.pid = own_pid);
            let pid = AtomicU32::new(0);
            let pane = ignore_pane(
                StartedCore::start(spawn_for("w1-p6"), &pid, connector_to(&core)).expect("start"),
            );
            assert_eq!(
                pane.link().launch.as_deref(),
                run_labels(&core)[LAUNCH_LABEL].as_str(),
                "this Mac's pane saves its run's label for a restore"
            );
            if replaced {
                core.add_terminal(json!({"address": "t1", "pid": other.id(), "state": "live",
                                          "labels": run_labels(&core)}));
            }
            pane.shutdown();
            super::super::terminate_session(&pane, PaneId::from_raw(6), own_pid, None);
            if replaced {
                assert_eq!(kills(&core), 0, "{:?}", core.methods());
                assert!(pane.replaced());
                assert!(still_runs(&mut own), "the stale pid was not swept");
                assert!(still_runs(&mut other), "the other program runs on");
            } else {
                assert_eq!(kills(&core), 1, "{:?}", core.methods());
                let until = Instant::now() + Duration::from_secs(10);
                while still_runs(&mut own) {
                    assert!(Instant::now() < until, "the sweep never reached it");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            end(own);
            end(other);
        }
    }

    // Fork issue 320, core-phase5 D5: a pane on a machine whose address
    // shows its own launch label with another pid (a far terminal someone
    // set `keep` on) does not attach to it and waits, as for any record
    // that is not its program; input is not sent and a close kills nothing.
    // Its own program there again attaches.
    #[test]
    fn a_machine_pane_never_takes_another_pid_with_its_launch() {
        let core = FakeCore::start();
        core.set_machine("loop", "connected");
        let (pane, exits) = machine_pane_on(&core, "loop");
        let link = pane.link();
        let launch = link.launch.expect("launch");
        assert_eq!(
            link.far_pid,
            Some(FAKE_CORE_PID),
            "the machine's pid, saved apart"
        );
        assert_eq!(link.program, None, "no local program identity");
        core.add_terminal(json!({"address": "loop/t1", "pid": 999, "state": "live",
                                  "labels": owned("w1-p6", &launch)}));
        drop_stream(&core);
        assert_eq!(exits.recv_timeout(NO_EXIT).ok(), None, "waits (D5)");
        assert_eq!(attaches(&core), 1, "not attached: {:?}", core.methods());
        assert!(pane.replaced());
        assert!(pane.try_send_bytes(Bytes::from_static(b"x")).is_err());
        assert!(matches!(pane.kill(), KillOutcome::Replaced));
        assert_eq!(kills(&core), 0, "{:?}", core.methods());

        core.add_terminal(
            json!({"address": "loop/t1", "pid": FAKE_CORE_PID, "state": "live",
                                  "labels": owned("w1-p6", &launch)}),
        );
        wait_for("its own program to attach", || attaches(&core) == 2);
        wait_for("the mark to clear", || !pane.replaced());
        pane.shutdown();
    }

    // Fork issue 320: a restore (a server restart or a live handoff) takes
    // only the run its link saved: on this Mac its pid and launch label, on
    // a machine its launch and the machine's pid. Another program at the
    // address is `Replaced`, never attached or killed. A link saved before
    // the fields (no pid, no launch) has nothing to compare: it attaches here
    // since its terminal is the one labelled for the pane.
    #[test]
    fn a_restore_attaches_only_the_run_its_link_saved() {
        let core = FakeCore::start();
        core.set_machine("loop", "connected");
        let mut own = labels("w1-p2");
        own.insert(LAUNCH_LABEL.into(), json!("L1"));
        core.add_terminal(
            json!({"address": "t7", "pid": FAKE_CORE_PID, "state": "live", "labels": own}),
        );
        core.add_terminal(json!({"address": "loop/t3", "pid": 888, "state": "live",
                                  "labels": owned("w1-p2", "L2")}));
        let local = |pid: u32, launch: Option<&str>| CoreReattach {
            pid,
            launch: launch.map(str::to_string),
            ..target("t7", "w1-p2")
        };
        let far = |pid: u32| CoreReattach {
            pid,
            ..machine_target("loop/t3", "w1-p2", "L2")
        };
        let pid = AtomicU32::new(0);
        for (case, target) in [
            ("another pid here", local(700, Some("L1"))),
            ("another launch here", local(FAKE_CORE_PID, Some("L0"))),
            ("another pid on the machine", far(800)),
        ] {
            let refused = StartedCore::reattach(target, &pid, connector_to(&core));
            assert!(
                matches!(refused, Err(ReattachError::Replaced(_))),
                "{case}: {:?}",
                refused.err()
            );
        }
        assert_eq!(attaches(&core), 0, "{:?}", core.methods());
        assert_eq!(kills(&core), 0, "{:?}", core.methods());
        for target in [
            local(FAKE_CORE_PID, Some("L1")),
            local(0, None),
            far(888),
            far(0),
        ] {
            let pane = ignore_pane(
                StartedCore::reattach(target, &pid, connector_to(&core)).expect("its run"),
            );
            pane.set_keep_on_drop(true);
            pane.shutdown();
        }
        assert_eq!(attaches(&core), 4);
    }

    // Fork issue 320 (review P1): core answered the run before its
    // program's pid was known. The pane takes the pid core shows when it
    // attaches to its own run, so a `keep` terminal's next program at the
    // address, with the run's launch label and another pid, is never
    // attached: the pane ends suspended as for any other program there.
    #[test]
    fn a_pid_core_shows_only_at_attach_is_the_one_a_reattach_compares() {
        let core = FakeCore::start_with(|config| config.run_reply_without_pid = true);
        let (exit_tx, exits) = std_mpsc::channel();
        let pid = AtomicU32::new(0);
        let pane = StartedCore::start_with(
            spawn_for("w1-p6"),
            &pid,
            connector_to(&core),
            short_policy(|_| crate::platform::ProcessStart::table(None)),
        )
        .expect("start")
        .into_pane(
            Box::new(|_: &[u8]| PtyReadResult {
                terminal_responses: Vec::new(),
            }),
            Box::new(move |reason| {
                let _ = exit_tx.send(reason);
            }),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        core.add_terminal(json!({"address": "t1", "pid": 999, "state": "live",
                                  "labels": run_labels(&core)}));
        drop_stream(&core);
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Suspended(SuspendCause::TerminalReplaced)),
            "{:?}",
            core.methods()
        );
        assert_eq!(attaches(&core), 1, "never attached: {:?}", core.methods());
        assert!(pane.replaced());
        pane.shutdown();
    }

    // Fork issue 320 (review P1): a live record that shows no pid never
    // stands for a program whose pid the pane knows.
    #[test]
    fn a_record_without_a_pid_is_not_the_program_the_pane_knows() {
        let core = FakeCore::start();
        core.add_terminal(json!({"address": "t7", "state": "live", "labels": labels("w1-p2")}));
        let pid = AtomicU32::new(0);
        let refused = StartedCore::reattach(
            CoreReattach {
                pid: 777,
                ..target("t7", "w1-p2")
            },
            &pid,
            connector_to(&core),
        );
        assert!(
            matches!(refused, Err(ReattachError::Replaced(_))),
            "{:?}",
            refused.err()
        );
        assert_eq!(attaches(&core), 0, "{:?}", core.methods());
    }

    // Fork issue 320 (review P1): a link saved without its run's pid and
    // launch label (one from before them) has nothing to compare. It
    // attaches only to the one live terminal of this Mac's core labelled
    // for the pane; with two, which is the pane's is not known, so neither
    // is attached. Once attached, the pane compares the pid and launch it
    // took: another program there is never killed.
    #[test]
    fn a_link_without_its_run_attaches_only_the_panes_one_labelled_terminal() {
        let core = FakeCore::start();
        let mut own = labels("w1-p2");
        own.insert(LAUNCH_LABEL.into(), json!("L1"));
        core.add_terminal(
            json!({"address": "t7", "pid": FAKE_CORE_PID, "state": "live",
                                  "labels": own.clone()}),
        );
        core.add_terminal(json!({"address": "t8", "pid": 888, "state": "live",
                                  "labels": labels("w1-p2")}));
        let pid = AtomicU32::new(0);
        let refused = StartedCore::reattach(target("t7", "w1-p2"), &pid, connector_to(&core));
        assert!(
            matches!(refused, Err(ReattachError::Replaced(_))),
            "{:?}",
            refused.err()
        );
        assert_eq!(attaches(&core), 0, "{:?}", core.methods());

        core.forget_terminal("t8");
        let pane = ignore_pane(
            StartedCore::reattach(target("t7", "w1-p2"), &pid, connector_to(&core))
                .expect("the pane's one labelled terminal"),
        );
        assert_eq!(
            pane.link().launch.as_deref(),
            Some("L1"),
            "saved from now on"
        );
        core.add_terminal(json!({"address": "t7", "pid": 999, "state": "live", "labels": own}));
        assert!(matches!(pane.kill(), KillOutcome::Replaced));
        assert_eq!(kills(&core), 0, "{:?}", core.methods());
        pane.set_keep_on_drop(true);
        pane.shutdown();
    }

    // Fork issue 320 (review P2): an attach refused because the terminal
    // shows another program leaves none of that program's output for the
    // pane. Its first paint, sent right after the attach answer, goes with
    // the refused attach, so once the pane's own program is back only its
    // own output reaches the pane's screen and detection.
    #[test]
    fn a_refused_attach_leaves_none_of_its_output_for_the_pane() {
        let core = FakeCore::start_with(|config| config.first_paint = b"own-1;".to_vec());
        core.set_machine("loop", "connected");
        let read = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&read);
        let pid = AtomicU32::new(0);
        let pane = StartedCore::start_with(
            machine_spawn("w1-p6"),
            &pid,
            connector_to(&core),
            short_policy(|_| crate::platform::ProcessStart::table(None)),
        )
        .expect("start")
        .into_pane(
            Box::new(move |bytes: &[u8]| {
                lock(&seen).extend_from_slice(bytes);
                PtyReadResult {
                    terminal_responses: Vec::new(),
                }
            }),
            Box::new(|_| {}),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        wait_for("the first paint", || lock(&read).as_slice() == b"own-1;");
        let launch = pane.link().launch.expect("launch");
        core.swap_on_attach(json!({"address": "loop/t1", "pid": 999, "state": "live",
                                    "labels": owned("w1-p6", &launch), "paint": "FOREIGN;"}));
        drop_stream(&core);
        wait_for("the refused attach", || attaches(&core) == 2);
        wait_for("the other program noticed", || pane.replaced());
        core.add_terminal(
            json!({"address": "loop/t1", "pid": FAKE_CORE_PID, "state": "live",
                                  "labels": owned("w1-p6", &launch), "paint": "own-2;"}),
        );
        wait_for("its own program again", || attaches(&core) == 3);
        wait_for("its own paint", || lock(&read).ends_with(b"own-2;"));
        assert_eq!(
            String::from_utf8_lossy(&lock(&read)),
            "own-1;own-2;",
            "nothing of the other program"
        );
        pane.shutdown();
    }

    /// One connection every pane shares, made anew once it closes, as the
    /// server's own connector does (sessions.rs).
    fn shared_connection(core: &FakeCore) -> Connector {
        let socket = core.socket.clone();
        let current: Arc<Mutex<Option<CoreClient>>> = Arc::default();
        Arc::new(move || {
            let mut current = lock(&current);
            if let Some(client) = current.as_ref().filter(|client| !client.is_closed()) {
                return Ok(client.clone());
            }
            let fresh = CoreClient::connect(&socket, None);
            if let Ok(client) = &fresh {
                *current = Some(client.clone());
            }
            fresh
        })
    }

    /// The fake core's program (pid 4242) runs, as far as the pane can tell.
    fn runs_as_4242(pid: u32) -> crate::platform::ProcessStart {
        crate::platform::ProcessStart::table((pid == 4242).then_some(7))
    }

    /// A started pane for `pane`, and everything it has read so far.
    fn reading_pane(pane: &str, connector: Connector) -> (CorePaneIo, Arc<Mutex<Vec<u8>>>) {
        let read = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&read);
        let pid = AtomicU32::new(0);
        let pane =
            StartedCore::start_with(spawn_for(pane), &pid, connector, short_policy(runs_as_4242))
                .expect("start")
                .into_pane(
                    Box::new(move |bytes: &[u8]| {
                        lock(&seen).extend_from_slice(bytes);
                        PtyReadResult {
                            terminal_responses: Vec::new(),
                        }
                    }),
                    Box::new(|_| {}),
                    Box::new(|_| {}),
                    Arc::new(AtomicBool::new(false)),
                )
                .expect("pane");
        (pane, read)
    }

    /// Whether `bytes` were sent to the pane's stream (a submission with
    /// an empty Enter): false while the pane has no stream, and then
    /// nothing was sent.
    fn sent(pane: &CorePaneIo, bytes: &'static [u8]) -> bool {
        pane.queue_user_input_submission(Bytes::from_static(bytes), Bytes::new(), Duration::ZERO)
            .ok()
            .and_then(|reply| reply.recv_timeout(Duration::from_secs(5)).ok())
            .is_some_and(|sent| sent.is_ok())
    }

    /// Pane A (`t1`) and pane B (`t2`) on one shared connection, on
    /// channels 1 and 2; then core restarts. On the new connection core
    /// does not find A's terminal while A's program runs, so A waits with
    /// no stream, and B attaches first and gets channel 1, A's old number.
    /// Returns A, B, B's reads and the shared connection.
    fn reconnect_with_a_waiting(
        core: &FakeCore,
    ) -> (CorePaneIo, CorePaneIo, Arc<Mutex<Vec<u8>>>, Connector) {
        let connector = shared_connection(core);
        let (a, _) = reading_pane("w1-p6", Arc::clone(&connector));
        let (b, b_read) = reading_pane("w1-p7", Arc::clone(&connector));
        assert_eq!(
            (core.channel_of(1, "t1"), core.channel_of(1, "t2")),
            (Some(1), Some(2)),
            "A and B on the first connection"
        );
        core.lose_track_of("t1", true);
        core.hang_up();
        wait_for("B attached on the new connection", || {
            core.channel_of(2, "t2").is_some()
        });
        assert_eq!(
            core.channel_of(2, "t2"),
            Some(1),
            "the new connection gives B the number A had"
        );
        // Core gives the stream before its answer reaches B: B holds it,
        // and the client routes it, once a key of B's is sent.
        wait_for("B holds its stream on the new connection", || {
            sent(&b, b"b-attached")
        });
        // A asks again only once its old stream has ended and it holds the
        // new connection.
        wait_for("A asked core for its terminal again", || {
            core.requests().iter().any(|request| {
                request["method"] == "terminal.get" && request["params"]["terminal"] == "t1"
            })
        });
        (a, b, b_read, connector)
    }

    // Fork issue 408: after a core reconnect, core numbers the streams anew
    // on the new connection, so a pane's old number can be another pane's.
    // A pane with no stream there yet sends nothing (its keys, replies and
    // resize reach no other pane); once it attaches again, its keys reach
    // its own stream only, and its resize is the size it attached at.
    #[test]
    fn after_a_core_reconnect_a_panes_input_reaches_only_its_own_terminal() {
        let core = FakeCore::start_with(|config| config.distinct_addresses = true);
        let (a, b, _, _) = reconnect_with_a_waiting(&core);

        let _ = a.try_send_bytes(Bytes::from_static(b"a-while-waiting"));
        a.write_terminal_response(|| Some(Bytes::from_static(b"a-reply")));
        a.resize(30, 100, 8, 16, vec![Bytes::from_static(b"a-resize-report")]);
        // The writer takes commands in order: this answer comes after all
        // of the above was handled.
        let waiting = a
            .queue_user_input_submission(
                Bytes::from_static(b"a-submit"),
                Bytes::from_static(b"\r"),
                Duration::ZERO,
            )
            .expect("queued")
            .recv_timeout(Duration::from_secs(5))
            .expect("answer");
        assert!(waiting.is_err(), "a pane with no stream sends nothing");

        core.lose_track_of("t1", false);
        wait_for("A attached on the new connection", || {
            core.channel_of(2, "t1").is_some()
        });
        assert_eq!(core.channel_of(2, "t1"), Some(2), "B's old number");
        let reattach = core
            .requests()
            .into_iter()
            .rev()
            .find(|request| {
                request["method"] == "terminal.attach" && request["params"]["terminal"] == "t1"
            })
            .expect("A's attach");
        assert_eq!(
            (
                reattach["params"]["rows"].as_u64(),
                reattach["params"]["cols"].as_u64()
            ),
            (Some(30), Some(100)),
            "the resize made while A waited is the size it attaches at"
        );

        // Core gave the stream before the pane took its answer: a key is
        // sent once the pane holds it.
        wait_for("A typed on its new stream", || sent(&a, b"a-key"));
        wait_for("B typed on its stream", || sent(&b, b"b-key"));
        wait_for("both keys reached core", || {
            let frames = core.received_on(2);
            frames.iter().any(|frame| frame.payload == b"a-key")
                && frames.iter().any(|frame| frame.payload == b"b-key")
        });
        let frames = core.received_on(2);
        let carrying = |bytes: &[u8]| -> Vec<(u32, u8)> {
            frames
                .iter()
                .filter(|frame| frame.payload == bytes)
                .map(|frame| (frame.channel, frame.kind))
                .collect()
        };
        assert_eq!(carrying(b"a-key"), [(2, kind::DATA)], "A's key, A's stream");
        assert_eq!(carrying(b"b-key"), [(1, kind::DATA)], "B's key, B's stream");
        let waited: [&[u8]; 4] = [
            b"a-while-waiting",
            b"a-reply",
            b"a-resize-report",
            b"a-submit",
        ];
        for bytes in waited {
            assert!(
                core.received().iter().all(|frame| frame.payload != bytes),
                "{} reached core",
                String::from_utf8_lossy(bytes)
            );
        }
        assert!(
            frames
                .iter()
                .filter(|frame| frame.channel == 1)
                .all(|frame| frame.kind != kind::RESIZE && frame.kind != kind::FACTS),
            "nothing of A's resize reached B: {frames:?}"
        );
        a.shutdown();
        b.shutdown();
    }

    // Fork issue 408, F5: closing a pane that has no stream on the new
    // connection yet detaches nothing: the other pane that holds its old
    // number keeps its stream, in core and in the client's routes.
    #[test]
    fn after_a_core_reconnect_closing_a_pane_leaves_the_other_panes_stream_flowing() {
        let core = FakeCore::start_with(|config| config.distinct_addresses = true);
        let (a, b, b_read, connector) = reconnect_with_a_waiting(&core);

        a.shutdown();
        // Core answers a later call on the connection only after it read
        // every frame sent before it, a CLOSE from A's close among them.
        connector()
            .expect("the connection")
            .call("server.status", json!({}), CALL_TIMEOUT)
            .expect("core answers");
        let frames = core.received_on(2);
        assert!(
            frames.iter().all(|frame| frame.kind != kind::CLOSE),
            "A's close detached nothing of B's: {frames:?}"
        );
        core.send(Frame::new(1, kind::DATA, b"b-output".to_vec()));
        wait_for("B read its output", || lock(&b_read).ends_with(b"b-output"));
        b.shutdown();
    }

    // Fork issue 408, F6: a pane opened on a terminal that had finished at
    // attach has no stream (channel 0 is core's JSON-RPC): its keys,
    // replies and resizes are not sent at all.
    #[test]
    fn a_pane_on_a_finished_terminal_sends_nothing() {
        let core = FakeCore::start_with(|config| config.attach_answers_finished = true);
        let (pane, exits, _unreachable) = pane_on(connector_to(&core), ReattachPolicy::default());
        assert_eq!(
            exits.recv_timeout(Duration::from_secs(5)).ok(),
            Some(ChildExitReason::Exited),
            "the pane reports its program's end"
        );

        let _ = pane.try_send_bytes(Bytes::from_static(b"typed"));
        pane.write_terminal_response(|| Some(Bytes::from_static(b"\x1b[0n")));
        pane.resize(30, 100, 8, 16, vec![Bytes::from_static(b"report")]);
        let submitted = pane
            .queue_user_input_submission(
                Bytes::from_static(b"line"),
                Bytes::from_static(b"\r"),
                Duration::ZERO,
            )
            .expect("queued")
            .recv_timeout(Duration::from_secs(5))
            .expect("answer");
        assert!(submitted.is_err(), "nothing sent");
        pane.shutdown();
        let frames = core.received();
        assert!(
            frames.iter().all(|frame| frame.channel == 0
                && frame.kind == kind::DATA
                && serde_json::from_slice::<Value>(&frame.payload)
                    .is_ok_and(|request| request["method"].is_string())),
            "only JSON-RPC requests: {frames:?}"
        );
    }

    /// The sizes (cols, rows) the client sent as RESIZE on stream `channel`
    /// of its `connection`th connection, in order.
    fn resizes_on(core: &FakeCore, connection: usize, channel: u32) -> Vec<(u16, u16)> {
        core.received_on(connection)
            .iter()
            .filter(|frame| frame.channel == channel && frame.kind == kind::RESIZE)
            .map(|frame| {
                (
                    u16::from_le_bytes([frame.payload[0], frame.payload[1]]),
                    u16::from_le_bytes([frame.payload[2], frame.payload[3]]),
                )
            })
            .collect()
    }

    // Fork issue 408 (review P2): a resize made while the pane's attach on
    // the new connection is in flight finds no stream, and the writer drops
    // it; once attached, the pane sends that size on its new stream. A
    // later resize is the size core keeps.
    #[test]
    fn a_resize_made_while_a_pane_reattaches_reaches_its_new_stream() {
        let core = FakeCore::start();
        let connector = shared_connection(&core);
        let (pane, _) = reading_pane("w1-p6", Arc::clone(&connector));
        core.hold_replies(vec!["terminal.attach"]);
        core.hang_up();
        wait_for("the pane asked to attach on the new connection", || {
            core.channel_of(2, "t1").is_some()
        });
        pane.resize(40, 120, 8, 16, Vec::new());
        // The writer takes commands in order: this answer comes after it
        // handled the resize, with no stream to send it on.
        assert!(
            !sent(&pane, b"while-attaching"),
            "the pane has no stream while its attach is in flight"
        );
        core.release_replies();
        let channel = core.channel_of(2, "t1").expect("the pane's new channel");
        wait_for(
            "the size made while attaching reached the new stream",
            || resizes_on(&core, 2, channel).last() == Some(&(120, 40)),
        );

        pane.resize(50, 130, 8, 16, Vec::new());
        // The writer sent the resize before this key, and core's answer to
        // a later call shows it read both.
        assert!(sent(&pane, b"after-attach"), "the pane holds its stream");
        connector()
            .expect("the connection")
            .call("server.status", json!({}), CALL_TIMEOUT)
            .expect("core answers");
        assert_eq!(
            resizes_on(&core, 2, channel).last(),
            Some(&(130, 50)),
            "the later resize is the size core keeps"
        );
        pane.shutdown();
    }

    /// A started pane that herdr sized to 24x80 (rows x cols), and its
    /// channel on the fake core's first connection.
    fn sized_pane(core: &FakeCore) -> (CorePaneIo, u32) {
        let (pane, _) = reading_pane("w1-p6", shared_connection(core));
        pane.resize(24, 80, 8, 16, Vec::new());
        let channel = core.channel_of(1, "t1").expect("the pane's channel");
        (pane, channel)
    }

    /// Core has read everything the pane's writer sent so far: the answer to
    /// a later call comes after it.
    fn writer_flushed(pane: &CorePaneIo, core: &FakeCore) {
        assert!(sent(pane, b"."), "the pane holds its stream");
        shared_connection(core)()
            .expect("the connection")
            .call("server.status", json!({}), CALL_TIMEOUT)
            .expect("core answers");
    }

    // Rex viewer D3: another viewer (a Rex block running `hc attach`) is the
    // active sizer. The pane's grid takes core's size, and the pane sends no
    // RESIZE back, however often herdr's layout asks for its own rect again.
    #[test]
    fn a_core_pane_follows_another_viewers_size_and_sends_nothing_back() {
        let core = FakeCore::start();
        let (pane, channel) = sized_pane(&core);
        wait_for("herdr's own size reached core", || {
            resizes_on(&core, 1, channel).last() == Some(&(80, 24))
        });

        assert_eq!(pane.follow_core_size(30, 100), Some((30, 100)));
        // The layout computes herdr's rect again, as it does on every frame.
        assert_eq!(pane.grid_size_for_rect(24, 80), (30, 100));
        assert_eq!(pane.grid_size_for_rect(24, 80), (30, 100));
        writer_flushed(&pane, &core);
        assert_eq!(
            resizes_on(&core, 1, channel),
            vec![(80, 24)],
            "only herdr's own size was ever sent"
        );
        pane.shutdown();
    }

    // Fork issue 522: a redraw sizes the terminal one row smaller and then
    // back to herdr's size, so the program repaints, and core ends at
    // herdr's size.
    #[test]
    fn a_redraw_nudge_shrinks_the_core_terminal_by_a_row_and_restores_it() {
        let core = FakeCore::start();
        let (pane, channel) = sized_pane(&core);
        wait_for("herdr's own size reached core", || {
            resizes_on(&core, 1, channel).last() == Some(&(80, 24))
        });

        pane.nudge_child_redraw();
        writer_flushed(&pane, &core);
        assert_eq!(
            resizes_on(&core, 1, channel),
            vec![(80, 24), (80, 23), (80, 24)],
            "one row less, then herdr's size again"
        );
        pane.shutdown();
    }

    /// What a sized pane's parser did, in order: a grid resize (rows, cols)
    /// or the bytes it parsed.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Parsed {
        Grid(u16, u16),
        Bytes(Vec<u8>),
    }

    /// A pane started on `core` whose parser logs, in order, the grid sizes
    /// it took and the bytes it parsed, sized by herdr to 40x120 (rows x
    /// cols), with its channel on the first connection.
    fn in_band_pane(core: &FakeCore) -> (CorePaneIo, Arc<Mutex<Vec<Parsed>>>, u32) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (bytes_log, grid_log) = (Arc::clone(&log), Arc::clone(&log));
        let pid = AtomicU32::new(0);
        let pane = StartedCore::start_with(
            spawn_for("w1-p6"),
            &pid,
            shared_connection(core),
            short_policy(runs_as_4242),
        )
        .expect("start")
        .into_pane_sized(
            Box::new(move |bytes: &[u8]| {
                lock(&bytes_log).push(Parsed::Bytes(bytes.to_vec()));
                PtyReadResult {
                    terminal_responses: Vec::new(),
                }
            }),
            Box::new(move |rows, cols| lock(&grid_log).push(Parsed::Grid(rows, cols))),
            Box::new(|_| {}),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        pane.resize(40, 120, 8, 16, Vec::new());
        let channel = core.channel_of(1, "t1").expect("the pane's channel");
        (pane, log, channel)
    }

    fn logged_until(log: &Arc<Mutex<Vec<Parsed>>>, last: &Parsed) -> Vec<Parsed> {
        wait_for("the parser reached the last frame", || {
            lock(log).last() == Some(last)
        });
        lock(log).clone()
    }

    // Fork issue 523: the driving attach asks for sizes in the stream.
    #[test]
    fn a_pane_attach_asks_core_for_sizes_in_its_stream() {
        let core = FakeCore::start_with(|config| config.resize_notifications = true);
        let (pane, _, _) = in_band_pane(&core);
        let attach = core
            .requests()
            .into_iter()
            .find(|request| request["method"] == "terminal.attach")
            .expect("an attach");
        assert_eq!(attach["params"]["resize_notifications"], true);
        pane.shutdown();
    }

    // Fork issue 523 (herdr-core's test, herdr's half): a phone sized the
    // terminal 60x20 and detached. Core sizes it back to herdr's 120x40 and
    // says so in the stream, then repaints: the grid takes herdr's size
    // before the repaint is parsed, and nothing is left followed.
    #[test]
    fn a_small_viewer_leaving_gives_the_grid_herdrs_size_before_the_repaint() {
        let core = FakeCore::start_with(|config| config.resize_notifications = true);
        let (pane, log, channel) = in_band_pane(&core);

        core.send_resize(channel, 60, 20);
        core.send(Frame::new(channel, kind::DATA, b"\x18phone".to_vec()));
        logged_until(&log, &Parsed::Bytes(b"\x18phone".to_vec()));
        assert_eq!(
            pane.grid_size_for_rect(40, 120),
            (20, 60),
            "the phone's size, followed"
        );
        assert_eq!(pane.own_size_while_following(), Some((40, 120)));

        core.send_resize(channel, 120, 40);
        core.send(Frame::new(channel, kind::DATA, b"\x18herdr".to_vec()));
        let parsed = logged_until(&log, &Parsed::Bytes(b"\x18herdr".to_vec()));
        assert_eq!(
            parsed,
            vec![
                Parsed::Grid(20, 60),
                Parsed::Bytes(b"\x18phone".to_vec()),
                Parsed::Grid(40, 120),
                Parsed::Bytes(b"\x18herdr".to_vec()),
            ],
            "each size before the paint drawn at it"
        );
        assert_eq!(pane.grid_size_for_rect(40, 120), (40, 120));
        assert_eq!(pane.own_size_while_following(), None, "not followed");
        pane.shutdown();
    }

    // Fork issue 523: core echoes herdr's own RESIZE in the stream; that is
    // not another viewer sizing the terminal.
    #[test]
    fn an_echo_of_herdrs_own_size_is_not_followed() {
        let core = FakeCore::start_with(|config| config.resize_notifications = true);
        let (pane, log, channel) = in_band_pane(&core);

        core.send_resize(channel, 120, 40);
        core.send(Frame::new(channel, kind::DATA, b"\x18echo".to_vec()));
        logged_until(&log, &Parsed::Bytes(b"\x18echo".to_vec()));

        assert_eq!(pane.own_size_while_following(), None);
        pane.resize(30, 100, 8, 16, Vec::new());
        writer_flushed(&pane, &core);
        assert_eq!(
            resizes_on(&core, 1, channel).last(),
            Some(&(100, 30)),
            "herdr still sizes the terminal from its rect"
        );
        pane.shutdown();
    }

    // Fork issue 525: core's own size notices are asked for where core has
    // them, and the older RESIZE frames stay the fallback.
    #[test]
    fn a_pane_attach_asks_for_size_control_only_where_core_has_it() {
        for has_it in [true, false] {
            let core = FakeCore::start_with(|config| {
                config.resize_notifications = true;
                config.size_control = has_it;
                if has_it {
                    config.features.push("size_control");
                }
            });
            let (pane, _, _) = in_band_pane(&core);
            let attach = core
                .requests()
                .into_iter()
                .find(|request| request["method"] == "terminal.attach")
                .expect("an attach");
            assert_eq!(attach["params"]["size_control"], has_it);
            assert_eq!(attach["params"]["resize_notifications"], true);
            assert_eq!(pane.sizes_in_stream(), has_it);
            assert_eq!(pane.follow_core_size(20, 60), None, "the stream's to say");
            pane.shutdown();
        }
    }

    // Fork issue 556: herdr's own resize waits for core's notice, so what
    // core sent before it is parsed at the size it was drawn for.
    #[test]
    fn a_size_herdr_asks_for_reaches_the_grid_with_cores_notice() {
        let core = FakeCore::start_with(|config| {
            config.size_control = true;
            config.features.push("size_control");
        });
        let (pane, log, channel) = in_band_pane(&core);

        pane.ask_size(30, 100, (8, 16), false);
        pane.ask_size(30, 100, (8, 16), false);
        wait_for("the size reached core", || {
            resizes_on(&core, 1, channel) == [(120, 40), (100, 30)]
        });
        assert!(lock(&log).is_empty(), "the grid waits");

        core.send(Frame::new(channel, kind::DATA, b"for 120x40".to_vec()));
        core.send_size_control(channel, 100, 30);
        core.send(Frame::new(channel, kind::DATA, b"for 100x30".to_vec()));
        assert_eq!(
            logged_until(&log, &Parsed::Bytes(b"for 100x30".to_vec())),
            vec![
                Parsed::Bytes(b"for 120x40".to_vec()),
                Parsed::Grid(30, 100),
                Parsed::Bytes(b"for 100x30".to_vec()),
            ],
        );
        assert_eq!(pane.grid_size_for_rect(30, 100), (30, 100), "not followed");
        writer_flushed(&pane, &core);
        assert_eq!(
            resizes_on(&core, 1, channel),
            [(120, 40), (100, 30)],
            "the same size is asked once"
        );
        pane.shutdown();
    }

    // Fork issue 560: core leaves the size as it is when the viewer that
    // sized the terminal leaves, and says nobody sizes it now. Herdr then asks
    // for its own size, but not while another viewer still leads.
    #[test]
    fn a_vacant_size_makes_herdr_size_the_terminal_again() {
        let core = FakeCore::start_with(|config| {
            config.size_control = true;
            config.features.push("size_control");
        });
        let (pane, log, channel) = in_band_pane(&core);
        wait_for("herdr's own size reached core", || {
            resizes_on(&core, 1, channel) == [(120, 40)]
        });

        core.send_vacant_size(channel, 120, 40);
        core.send(Frame::new(
            channel,
            kind::SIZE_CONTROL,
            vec![60, 0, 20, 0, 0],
        ));
        core.send(Frame::new(channel, kind::DATA, b"phone".to_vec()));
        logged_until(&log, &Parsed::Bytes(b"phone".to_vec()));
        assert_eq!(
            resizes_on(&core, 1, channel),
            [(120, 40)],
            "nothing while the size is herdr's or the phone leads"
        );

        core.send_vacant_size(channel, 60, 20);
        wait_for("herdr asked for its own size", || {
            resizes_on(&core, 1, channel) == [(120, 40), (120, 40)]
        });
        core.send_size_control(channel, 120, 40);
        logged_until(&log, &Parsed::Grid(40, 120));
        assert_eq!(pane.own_size_while_following(), None, "not followed");
        pane.shutdown();
    }

    // A size that never left herdr is asked for again by the next layout
    // pass: the grid would wait for its notice for good.
    #[test]
    fn a_size_that_could_not_be_queued_is_not_taken_as_asked() {
        let core = FakeCore::start_with(|config| {
            config.size_control = true;
            config.features.push("size_control");
        });
        let (pane, _, _) = in_band_pane(&core);
        lock(&pane.writer).take();
        pane.ask_size(30, 100, (8, 16), false);
        assert_eq!(*lock(&pane.shared.size), (40, 120));
        pane.shutdown();
    }

    // Fork issue 523: with sizes in the stream, the viewer subscription's
    // size event is not a second source; an older core that did not say yes
    // keeps that path as it was.
    #[test]
    fn the_subscription_size_counts_only_where_core_sends_no_in_stream_sizes() {
        let in_band = FakeCore::start_with(|config| config.resize_notifications = true);
        let (pane, _, _) = in_band_pane(&in_band);
        assert_eq!(pane.follow_core_size(20, 60), None, "the stream's to say");
        assert_eq!(pane.own_size_while_following(), None);
        pane.shutdown();

        let older = FakeCore::start();
        let (pane, _, _) = in_band_pane(&older);
        assert_eq!(pane.follow_core_size(20, 60), Some((20, 60)));
        assert_eq!(pane.own_size_while_following(), Some((40, 120)));
        pane.shutdown();
    }

    #[test]
    fn a_redraw_nudge_of_a_two_row_terminal_shrinks_a_column_instead() {
        assert_eq!(nudge_size((24, 80)), (23, 80));
        assert_eq!(nudge_size((2, 80)), (2, 79));
        assert_eq!(nudge_size((2, 4)), (2, 4), "too small to shrink: no nudge");
    }

    // Rex viewer D3: herdr takes the size back only when its own rect changes
    // (a person resizes the herdr window or splits a pane).
    #[test]
    fn a_followed_core_pane_takes_the_size_again_when_herdrs_rect_changes() {
        let core = FakeCore::start();
        let (pane, channel) = sized_pane(&core);
        pane.follow_core_size(30, 100);

        assert_eq!(pane.grid_size_for_rect(20, 70), (20, 70));
        pane.resize(20, 70, 8, 16, Vec::new());
        writer_flushed(&pane, &core);
        assert_eq!(
            resizes_on(&core, 1, channel).last(),
            Some(&(70, 20)),
            "herdr's new rect is sent"
        );
        assert_eq!(
            pane.grid_size_for_rect(20, 70),
            (20, 70),
            "and no follow is left"
        );
        pane.shutdown();
    }

    // Rex viewer D3, no echo loop: a size event that is herdr's own size
    // (core confirming a RESIZE) ends the follow and sends nothing.
    #[test]
    fn core_confirming_herdrs_own_size_ends_the_follow_without_a_resize() {
        let core = FakeCore::start();
        let (pane, channel) = sized_pane(&core);
        wait_for("herdr's own size reached core", || {
            resizes_on(&core, 1, channel).last() == Some(&(80, 24))
        });
        pane.follow_core_size(30, 100);

        assert_eq!(pane.follow_core_size(24, 80), Some((24, 80)));
        assert_eq!(pane.grid_size_for_rect(24, 80), (24, 80));
        writer_flushed(&pane, &core);
        assert_eq!(resizes_on(&core, 1, channel), vec![(80, 24)]);
        pane.shutdown();
    }

    // Rex viewer D7 (V15), the user's rule of 2026-12-03: stray keys must not stop a
    // send for good. A draft holds typed sends only while fresh: a short one
    // (3 characters or fewer) for 10 s after its last key, any other for 120 s
    // (every draft, when core does not say its length). A stale one is
    // cleared and typed over. A core that reported nothing holds nothing.
    #[test]
    fn a_draft_holds_typed_sends_only_while_it_is_fresh() {
        let core = FakeCore::start();
        let (pane, _) = sized_pane(&core);
        let now = 1_700_000_000_000;
        let around = |window: u64| (now - window + 1, now - window);
        assert_eq!(
            pane.viewer_draft_at(now),
            ViewerDraft::Clear,
            "nothing reported: today's behaviour"
        );

        // A long draft: 120 s.
        let (fresh, stale) = around(VIEWER_DRAFT_WINDOW_MS);
        pane.note_viewer_input(true, fresh, Some(40));
        assert_eq!(pane.viewer_draft_at(now), ViewerDraft::Fresh);
        pane.note_viewer_input(true, stale, Some(40));
        assert_eq!(
            pane.viewer_draft_at(now),
            ViewerDraft::Stale {
                chars: Some(40),
                at_ms: stale
            }
        );

        // A short draft (a stray key or two): 10 s.
        let (fresh, stale) = around(VIEWER_SHORT_DRAFT_WINDOW_MS);
        pane.note_viewer_input(true, fresh, Some(3));
        assert_eq!(pane.viewer_draft_at(now), ViewerDraft::Fresh);
        pane.note_viewer_input(true, stale, Some(3));
        assert_eq!(
            pane.viewer_draft_at(now),
            ViewerDraft::Stale {
                chars: Some(3),
                at_ms: stale
            }
        );
        pane.note_viewer_input(true, stale, Some(4));
        assert_eq!(
            pane.viewer_draft_at(now),
            ViewerDraft::Fresh,
            "four characters is not short: still inside 120 s"
        );

        // No length from core: every draft gets the long window.
        pane.note_viewer_input(true, stale, None);
        assert_eq!(pane.viewer_draft_at(now), ViewerDraft::Fresh);

        // No draft left, however recent the key.
        pane.note_viewer_input(false, now - 1_000, None);
        assert_eq!(pane.viewer_draft_at(now), ViewerDraft::Clear);
        pane.shutdown();
    }

    // A message held back for the longest wait goes ahead as if the draft
    // were stale, however fresh the draft; a draft that goes away or a send
    // that goes ahead ends the wait.
    #[test]
    fn a_held_send_never_waits_more_than_ten_minutes() {
        let core = FakeCore::start();
        let (pane, _) = sized_pane(&core);
        let now = 1_700_000_000_000;
        pane.note_viewer_input(true, now, Some(40));
        assert_eq!(
            pane.viewer_draft_at(now),
            ViewerDraft::Fresh,
            "first refusal"
        );
        // The person keeps typing: the draft stays fresh to the minute.
        let at_ms = now + VIEWER_MAX_WAIT_MS - 1_000;
        pane.note_viewer_input(true, at_ms, Some(80));
        assert_eq!(
            pane.viewer_draft_at(now + VIEWER_MAX_WAIT_MS - 500),
            ViewerDraft::Fresh,
            "not yet ten minutes"
        );
        assert_eq!(
            pane.viewer_draft_at(now + VIEWER_MAX_WAIT_MS),
            ViewerDraft::Stale {
                chars: Some(80),
                at_ms
            },
            "ten minutes of waiting ends it"
        );
        // The send went ahead: the wait starts over for the next one.
        assert_eq!(
            pane.viewer_draft_at(now + VIEWER_MAX_WAIT_MS + 1),
            ViewerDraft::Fresh
        );
        // A draft that is gone ends the wait too.
        pane.note_viewer_input(false, now + VIEWER_MAX_WAIT_MS + 2, None);
        assert_eq!(
            pane.viewer_draft_at(now + VIEWER_MAX_WAIT_MS + 3),
            ViewerDraft::Clear
        );
        pane.note_viewer_input(true, now + 2 * VIEWER_MAX_WAIT_MS, Some(40));
        assert_eq!(
            pane.viewer_draft_at(now + 2 * VIEWER_MAX_WAIT_MS),
            ViewerDraft::Fresh,
            "a new draft starts a new wait"
        );
        pane.shutdown();
    }

    // A size over the grid budget is ignored.
    #[test]
    fn a_core_pane_ignores_a_size_over_the_budget() {
        let core = FakeCore::start();
        let (pane, _) = sized_pane(&core);
        assert_eq!(pane.follow_core_size(65_535, 65_535), None);
        assert_eq!(pane.follow_core_size(0, 80), None);
        assert_eq!(pane.grid_size_for_rect(24, 80), (24, 80));
        pane.shutdown();
    }

    // Fork issue 408 (review P2): a pane closed while its attach on the new
    // connection is in flight has no stream to detach then; the stream that
    // attach gets is detached once it is answered, so core keeps no viewer
    // for a closed pane while the connection stays up.
    #[test]
    fn a_pane_closed_while_it_reattaches_detaches_the_stream_it_gets() {
        let core = FakeCore::start();
        // The test keeps the connection up, as another pane would.
        let connector = shared_connection(&core);
        let (pane, _) = reading_pane("w1-p6", Arc::clone(&connector));
        core.hold_replies(vec!["terminal.attach"]);
        core.hang_up();
        wait_for("the pane asked to attach on the new connection", || {
            core.channel_of(2, "t1").is_some()
        });
        pane.shutdown();
        core.release_replies();
        let channel = core.channel_of(2, "t1").expect("the pane's new channel");
        wait_for("the pane detached the stream its attach got", || {
            core.received_on(2)
                .iter()
                .any(|frame| frame.channel == channel && frame.kind == kind::CLOSE)
        });
    }

    // Fork issue 408 (second review, P2): a view's far size changes twice
    // while its attach on the new connection is in flight. Its writer
    // records the first size as sent and is held before sending it until
    // the attach is done and the pane reads its new stream. The size core
    // keeps is the later one: only the writer decides and sends a resize,
    // in the order the sizes came, so the first size, sent late, never
    // stays after the later one.
    #[test]
    fn a_view_resized_while_it_reattaches_ends_at_its_latest_size() {
        let core = FakeCore::start();
        let address = "view-order/t1";
        core.add_terminal(
            json!({"address": address, "state": "live", "cols": 100, "rows": 30,
            "labels": {"herdr.session": "herdr", "herdr.pane_id": "w1:p1"}}),
        );
        let connector = shared_connection(&core);
        let read = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&read);
        let pane = StartedCore::view(
            PaneId::from_raw(43),
            "herdr".into(),
            address.into(),
            (30, 100),
            Arc::clone(&connector),
        )
        .expect("view")
        .into_pane(
            Box::new(move |bytes: &[u8]| {
                lock(&seen).extend_from_slice(bytes);
                PtyReadResult {
                    terminal_responses: Vec::new(),
                }
            }),
            Box::new(|_| {}),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        core.hold_replies(vec!["terminal.attach"]);
        core.hang_up();
        wait_for("the view asked to attach on the new connection", || {
            core.channel_of(2, address).is_some()
        });
        let (held, go) = test_gate::hold(PaneId::from_raw(43), "view resize 25x90");
        assert!(pane.follow_far_size(25, 90));
        assert!(pane.follow_far_size(20, 80));
        held.recv_timeout(Duration::from_secs(5))
            .expect("the writer is held before it sends the first size");

        core.release_replies();
        let channel = core.channel_of(2, address).expect("the view's new channel");
        // The parser reads the new stream only once its attach is done.
        core.send(Frame::new(channel, kind::DATA, b"after-attach".to_vec()));
        wait_for("the view reads its new stream", || {
            lock(&read).ends_with(b"after-attach")
        });
        let _ = go.send(());
        // The writer takes commands in order: this answer comes after it
        // handled both sizes, and core's answer to a later call shows it
        // read everything sent before.
        pane.queue_user_input_submission(Bytes::from_static(b"k"), Bytes::new(), Duration::ZERO)
            .expect("queued")
            .recv_timeout(Duration::from_secs(5))
            .expect("answer")
            .expect("typed on the new stream");
        connector()
            .expect("the connection")
            .call("server.status", json!({}), CALL_TIMEOUT)
            .expect("core answers");
        assert_eq!(
            resizes_on(&core, 2, channel).last(),
            Some(&(80, 20)),
            "the later far size is the size core keeps"
        );
        pane.shutdown();
    }

    // Fork issue 408 (third review, P2): a view attaches at S, its far
    // size goes to A and back to S while the attach is in flight, and its
    // writer sends A on the new stream just before it learns of the attach.
    // Core must not keep A: the attach sends the size the view follows now
    // even when it equals the size the attach asked for.
    #[test]
    fn a_view_resized_away_and_back_while_it_reattaches_ends_at_its_size() {
        let core = FakeCore::start();
        let address = "view-back/t1";
        core.add_terminal(
            json!({"address": address, "state": "live", "cols": 100, "rows": 30,
            "labels": {"herdr.session": "herdr", "herdr.pane_id": "w1:p1"}}),
        );
        let connector = shared_connection(&core);
        let read = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&read);
        let pane = StartedCore::view(
            PaneId::from_raw(44),
            "herdr".into(),
            address.into(),
            (30, 100),
            Arc::clone(&connector),
        )
        .expect("view")
        .into_pane(
            Box::new(move |bytes: &[u8]| {
                lock(&seen).extend_from_slice(bytes);
                PtyReadResult {
                    terminal_responses: Vec::new(),
                }
            }),
            Box::new(|_| {}),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        core.hold_replies(vec!["terminal.attach"]);
        core.hang_up();
        wait_for("the view asked to attach on the new connection", || {
            core.channel_of(2, address).is_some()
        });
        let (held, go) = test_gate::hold(PaneId::from_raw(44), "view resize 25x90");
        assert!(pane.follow_far_size(25, 90));
        held.recv_timeout(Duration::from_secs(5))
            .expect("the writer is held before it sends A");

        core.release_replies();
        let channel = core.channel_of(2, address).expect("the view's new channel");
        core.send(Frame::new(channel, kind::DATA, b"after-attach".to_vec()));
        wait_for("the view reads its new stream", || {
            lock(&read).ends_with(b"after-attach")
        });
        // The attach is done, so its `Attached` is queued; S comes after it.
        assert!(pane.follow_far_size(30, 100));
        let _ = go.send(());
        pane.queue_user_input_submission(Bytes::from_static(b"k"), Bytes::new(), Duration::ZERO)
            .expect("queued")
            .recv_timeout(Duration::from_secs(5))
            .expect("answer")
            .expect("typed on the new stream");
        connector()
            .expect("the connection")
            .call("server.status", json!({}), CALL_TIMEOUT)
            .expect("core answers");
        let resizes = resizes_on(&core, 2, channel);
        assert!(
            resizes.contains(&(90, 25)),
            "the writer sent A on the new stream: {resizes:?}"
        );
        assert_eq!(
            resizes.last(),
            Some(&(100, 30)),
            "core ends at the size the view follows"
        );
        pane.shutdown();
    }

    // Fork issue 408 (second review, P2): core sends past the stream's
    // credit while the parser is busy, so the client drops the stream and
    // the connection stays up. The parser takes the stream to detach it,
    // and the pane closes right then: the close finds no stream, so the
    // parser still detaches the one it took, or core keeps a viewer for a
    // closed pane.
    #[test]
    fn a_pane_closed_as_its_stream_drops_still_detaches_it() {
        let core = FakeCore::start();
        // The test keeps the connection up, as another pane would.
        let connector = shared_connection(&core);
        let (hold_read, read_held) = std_mpsc::channel::<()>();
        let (let_read, read_go) = std_mpsc::channel::<()>();
        let pid = AtomicU32::new(0);
        let mut spawn = spawn_for("w1-p6");
        spawn.pane_id = PaneId::from_raw(408);
        let pane = StartedCore::start_with(
            spawn,
            &pid,
            Arc::clone(&connector),
            short_policy(runs_as_4242),
        )
        .expect("start")
        .into_pane(
            Box::new(move |bytes: &[u8]| {
                if bytes == b"hold" {
                    let _ = hold_read.send(());
                    let _ = read_go.recv_timeout(Duration::from_secs(10));
                }
                PtyReadResult {
                    terminal_responses: Vec::new(),
                }
            }),
            Box::new(|_| {}),
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("pane");
        let channel = core.channel_of(1, "t1").expect("the pane's channel");
        core.send(Frame::new(channel, kind::DATA, b"hold".to_vec()));
        read_held
            .recv_timeout(Duration::from_secs(5))
            .expect("the parser is busy reading");
        for _ in 0..4 {
            core.send(Frame::new(
                channel,
                kind::DATA,
                vec![b'x'; CREDIT_WINDOW as usize],
            ));
        }
        // Core answers after the output above, so the client has routed it
        // and dropped the stream.
        connector()
            .expect("the connection")
            .call("server.status", json!({}), CALL_TIMEOUT)
            .expect("core answers");
        let (lost, go) = test_gate::hold(PaneId::from_raw(408), "stream lost");
        let _ = let_read.send(());
        lost.recv_timeout(Duration::from_secs(5))
            .expect("the parser took the dropped stream");
        pane.shutdown();
        let _ = go.send(());
        wait_for("the parser detached the stream it took", || {
            core.received_on(1)
                .iter()
                .any(|frame| frame.channel == channel && frame.kind == kind::CLOSE)
        });
        assert!(!core.client_hung_up(), "the connection stayed up");
    }

    /// A real program on a pty of its own, standing in for the program core
    /// runs: the mirror writes into this program's terminal, and the master
    /// side shows what arrived there.
    struct TtyProgram {
        pid: u32,
        child: Box<dyn portable_pty::Child + Send + Sync>,
        master: Box<dyn portable_pty::MasterPty + Send>,
        /// Reading starts with the first `read_for`, so a test can fill the
        /// terminal's buffer while nobody drains it.
        reader: Option<Box<dyn std::io::Read + Send>>,
        output: Option<std_mpsc::Receiver<Vec<u8>>>,
    }

    impl TtyProgram {
        fn start() -> Self {
            use portable_pty::{native_pty_system, CommandBuilder, PtySize};
            let pair = native_pty_system()
                .openpty(PtySize {
                    rows: 24,
                    cols: 80,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .expect("openpty");
            let mut command = CommandBuilder::new("sleep");
            command.arg("30");
            let child = pair.slave.spawn_command(command).expect("spawn sleep");
            drop(pair.slave);
            let pid = child.process_id().expect("sleep pid");
            let reader = pair.master.try_clone_reader().expect("master reader");
            Self {
                pid,
                child,
                master: pair.master,
                reader: Some(reader),
                output: None,
            }
        }

        /// Everything that reaches the master within `wait`.
        fn read_for(&mut self, wait: Duration) -> Vec<u8> {
            if let Some(mut reader) = self.reader.take() {
                let (tx, rx) = std_mpsc::channel();
                self.output = Some(rx);
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(read) = reader.read(&mut buf) {
                        if read == 0 || tx.send(buf[..read].to_vec()).is_err() {
                            return;
                        }
                    }
                });
            }
            let output = self.output.as_ref().expect("reader started");
            let until = Instant::now() + wait;
            let mut got = Vec::new();
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                match output.recv_timeout(left) {
                    Ok(chunk) => got.extend_from_slice(&chunk),
                    Err(_) => break,
                }
            }
            got
        }

        /// Fills the terminal's output buffer, with nobody reading, until a
        /// write would block.
        fn fill_output_buffer(&self) {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let path = self.master.tty_name().expect("slave path");
            let mut slave = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
                .open(path)
                .expect("open slave");
            let chunk = [b'x'; 512];
            for _ in 0..4096 {
                match slave.write(&chunk) {
                    Ok(_) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return,
                    Err(err) => panic!("filling the terminal: {err}"),
                }
            }
            panic!("the terminal's buffer never filled");
        }
    }

    impl Drop for TtyProgram {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// Waits until the parser took the record waiting in the pane's slot: it
    /// offers it and tries the write in that same wake.
    fn wait_mirror_taken(pane: &CorePaneIo) {
        wait_for("the parser took the mirrored record", || {
            lock(&pane.shared.mirror_slot).is_none()
        });
    }

    fn status(word: crate::pane::runtime_io::CoreStatusWord) -> CoreStatusRecord {
        CoreStatusRecord::Report {
            word,
            app: crate::pane::runtime_io::CoreStatusApp::parse("claude"),
        }
    }

    // Issue 398 (16): a mirrored record is written once into the program's
    // own terminal; a record already written is not written again on the
    // wake an equal offer causes. Without `mirror.written(write)` the same
    // record goes out on every wake.
    #[test]
    fn a_mirrored_status_is_written_to_the_programs_terminal_once() {
        use crate::pane::runtime_io::CoreStatusWord::{Idle, Working};
        let mut program = TtyProgram::start();
        let core = FakeCore::start_with(|config| config.pid = program.pid);
        let (pane, _exits, _unreachable) = pane_on(
            connector_to(&core),
            short_policy(crate::platform::process_start),
        );

        pane.mirror_status(status(Working));
        assert_eq!(
            program.read_for(Duration::from_millis(800)),
            status(Working).encode(),
            "the record reaches the program's terminal"
        );

        // The same record again wakes the parser; nothing is written. The
        // next, different record shows nothing came between.
        // The parser offers it and, quiet long since, writes it in the same
        // wake if it is not suppressed, so before the next record.
        pane.mirror_status(status(Working));
        wait_mirror_taken(&pane);
        pane.mirror_status(status(Idle));
        assert_eq!(
            program.read_for(Duration::from_millis(800)),
            status(Idle).encode(),
            "only the new record, not the one already written"
        );
        pane.shutdown();
    }

    // Issue 398 (16): a full terminal buffer keeps the record for a retry.
    // Were `busy` dropped like another failure, the record would never come.
    #[test]
    fn a_mirrored_status_waits_for_a_full_terminal_and_is_written_when_it_drains() {
        use crate::pane::runtime_io::CoreStatusWord::Blocked;
        let mut program = TtyProgram::start();
        let core = FakeCore::start_with(|config| config.pid = program.pid);
        let (pane, _exits, _unreachable) = pane_on(
            connector_to(&core),
            short_policy(crate::platform::process_start),
        );
        program.fill_output_buffer();

        pane.mirror_status(status(Blocked));
        // The first write must meet the full buffer: once the parser took the
        // record, nothing drains the terminal until the quiet gate and a busy
        // retry have both had ample time to pass.
        wait_mirror_taken(&pane);
        std::thread::sleep(super::super::status_mirror::QUIET + Duration::from_millis(600));
        let record = status(Blocked).encode();
        let mut got = Vec::new();
        let until = Instant::now() + Duration::from_secs(10);
        while !got.windows(record.len()).any(|window| window == record) {
            assert!(
                Instant::now() < until,
                "the record was dropped, not retried"
            );
            got.extend(program.read_for(Duration::from_millis(100)));
        }
        pane.shutdown();
    }
}
