//! The pane backend seam (openspec/changes/runtime-seam): the one place a
//! pane reaches the terminal program it shows. Today its only real backend is
//! the PTY actor; the herdr-core backend joins it in phase 2.

use bytes::Bytes;
use tokio::sync::mpsc;
#[cfg(test)]
use tokio::sync::watch;

use crate::pty::actor::PtyIoActorHandle;
/// What the pane's read callback returns to the backend: replies to write back.
pub(in crate::pane) use crate::pty::actor::PtyReadResult;
/// The read callback a backend calls for every chunk.
pub(in crate::pane) use crate::pty::actor::ReadCallback;

mod choice;
#[cfg(unix)]
mod core_backend;
#[cfg(unix)]
mod core_labels;
mod core_status;
mod pty;

/// The Enter gate `agent.message` hands the writer (fork issue 514), named
/// through the seam so callers outside it do not reach into the PTY layer.
pub(crate) use crate::pty::{SubmitGate, SUBMIT_GATE_REFUSED};
pub(crate) use choice::PtyReason;
pub(crate) use choice::{set_core_pty_panes, stable_name, RuntimeChoice};

#[cfg(all(test, unix))]
pub(crate) use core_backend::fake::{FakeConfig, FakeCore, FAKE_CORE_PID};
#[cfg(unix)]
pub(crate) use core_backend::machines as core_machines;
#[cfg(all(test, unix))]
pub(crate) use core_backend::start_hooks as core_start_hooks;
#[cfg(unix)]
pub(crate) use core_backend::view_link;
#[cfg(unix)]
pub(crate) use core_backend::{view_connector, Connector as CoreConnector};
#[cfg(unix)]
pub(crate) use core_backend::{MachineProgram, MachineSpawn};
#[cfg(unix)]
pub(crate) use core_labels::{
    CoreAddress, CoreFact, CoreSize, CoreViewerFact, CoreViewerInput, LabelWrite, Observed,
    ViewerDraft,
};
pub(crate) use core_status::{CoreStatusApp, CoreStatusRecord, CoreStatusWord};

/// What to start in a pane. `command` stays a `portable_pty::CommandBuilder`
/// for now (runtime-seam design D5).
pub(in crate::pane) struct SpawnSpec {
    pub rows: u16,
    pub cols: u16,
    pub command: portable_pty::CommandBuilder,
    /// Logged when the program cannot be started.
    pub spawn_error_message: &'static str,
    /// The core machine the program runs on instead of this Mac
    /// (core-phase5 D5); `command` then gives only the pane's identity.
    #[cfg(unix)]
    pub machine: Option<MachineSpawn>,
}

/// A pane's program in herdr-core, saved with the pane so the next server
/// attaches to it instead of starting it again (core-backend D10).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoreTerminalLink {
    /// The core session the program runs in: `default` (or `herdr`, where
    /// earlier builds put it) for a release build's default herdr session,
    /// else `herdr-<name>` or `herdrdev[-<name>]` (core-phase3 D5).
    pub session: String,
    /// The terminal's address in that session (`t7`).
    pub address: String,
    /// The program as herdr saw it at attach, `None` when core gave no pid
    /// or the link predates the field (core-phase3 D1b).
    pub program: Option<crate::platform::ProgramIdentity>,
    /// The agent detection saw in the program, which a shell may have
    /// started with a pid of its own and which can outlive it (security
    /// review M3, Sol H6). `None` when detection saw none.
    pub agent: Option<crate::platform::ProgramIdentity>,
    /// The `herdr.launch` label of the program's run: for a pane on a core
    /// machine, it attaches to, ends with and kills only a terminal shown to
    /// carry it (core-phase5 security review M2); on this Mac, a restore
    /// attaches only to a terminal that shows it (fork issue 320). `None`
    /// in links saved before it, and when core showed none.
    pub launch: Option<String>,
    /// The pid core reported for a pane on a core machine: the machine's,
    /// never a process of this Mac, compared only with that machine's
    /// record of the terminal, so a restore does not attach another
    /// program at the address (fork issue 320). `None` on this Mac (its
    /// pid is in `program`) and in links saved before it.
    pub far_pid: Option<u32>,
    /// The folder of a pane on a core machine, there: far metadata the save
    /// keeps, never a folder of this Mac (security review M1). `None` when
    /// unknown and on this Mac.
    pub machine_cwd: Option<std::path::PathBuf>,
}

/// A herdr-core program's run as core showed it at attach: the
/// `herdr.launch` label its terminal carries and its pid, 0 when unknown.
/// A guarded pane action names these (core-phase5 D7, fork issue 316).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoreProgramRun {
    pub launch: Option<String>,
    pub pid: u32,
}

/// The program a guarded pane action names, checked against core's live
/// record of the pane's terminal (core-phase5 D7, fork issue 317 M1): its
/// address in the primary session (`t7`), its pid and its `herdr.launch`
/// label.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(unix), allow(dead_code))] // only the Unix-only core backend reads pid and launch
pub struct CoreRunCheck<'a> {
    pub terminal: &'a str,
    pub pid: u32,
    pub launch: &'a str,
}

/// Why a guarded close did not end the pane's program (fork issue 321):
/// the pane stays, so its close never answers success while the program
/// runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardedEndRefusal {
    /// Core does not show the program the check names: nothing was killed.
    Mismatch(String),
    /// The program was the one named, but core did not confirm its end:
    /// the kill was refused, timed out or did not take.
    #[cfg_attr(not(unix), allow(dead_code))] // only the Unix-only core backend ends a program
    NotEnded(String),
}

impl CoreTerminalLink {
    /// The core machine the program runs on (`host-b` in `host-b/t7`),
    /// `None` on this Mac's own core and for an address that does not parse
    /// (core-phase5 D5). Parsed as every other core address is, by
    /// `CoreAddress`; without the core backend there are no machines.
    pub fn machine(&self) -> Option<String> {
        #[cfg(unix)]
        {
            core_machines::machine_of_address(&self.address).map(|machine| machine.to_string())
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// For a program on a core machine, its terminal's address on that
    /// machine's own core (`t7` in `host-b/t7`); `None` on this Mac.
    pub fn machine_address(&self) -> Option<String> {
        #[cfg(unix)]
        {
            core_machines::machine_terminal_of_address(&self.address)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// For a program on a core machine, the core session on that machine its
    /// terminal lives in, as the machine's record names it; `None` on this
    /// Mac and when the record cannot be read.
    pub fn machine_core_session(&self) -> Option<String> {
        #[cfg(unix)]
        {
            let machine = core_machines::machine_of_address(&self.address)?;
            crate::core_machine::remote_core_session(&machine)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

/// A live herdr-core terminal labelled for this herdr session that no pane
/// shows (D10 "Orphans").
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))] // only the Unix-only core backend finds one
pub(crate) struct UnclaimedCoreTerminal {
    /// The core session it lives in (core-phase3 D6).
    pub session: String,
    pub address: String,
    /// The pane it was started for (`herdr.pane_id`), when labelled.
    pub pane_id: Option<String>,
}

/// The link a new pane attaches to the orphan `address` of core session
/// `session` with, and its folder (fork issue 347). `Err` says why it is
/// not adopted.
#[cfg(unix)]
pub(crate) fn orphan_core_link(
    session: &str,
    address: &str,
) -> Result<(CoreTerminalLink, Option<std::path::PathBuf>), String> {
    core_backend::orphan_link(session, address)
}

/// Ends the orphan `address` of core session `session` (fork issue 347).
#[cfg(unix)]
pub(crate) fn end_orphan_core_terminal(session: &str, address: &str) -> Result<(), String> {
    core_backend::end_orphan(session, address)
}

/// A herdr-core program a pane's close could not confirm ended (fork issue
/// 347): it may run on with no pane.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))] // only the Unix-only core backend reports one
pub(crate) struct UnendedCoreProgram {
    pub session: String,
    pub address: String,
    /// What core answered, or why it did not.
    pub why: String,
}

/// Live herdr-core terminals labelled for this session that no pane claimed,
/// in every core session herdr knows. `claimed` holds `(session, address)`
/// pairs (core-phase3 D5, D6). Empty without a core.
pub(crate) fn unclaimed_core_terminals(claimed: &[(String, String)]) -> Vec<UnclaimedCoreTerminal> {
    #[cfg(unix)]
    {
        core_backend::unclaimed_terminals(claimed)
    }
    #[cfg(not(unix))]
    {
        let _ = claimed;
        Vec::new()
    }
}

/// `unclaimed_core_terminals` whether or not this server uses core now: the
/// ones a person's `pane.orphan.*` request looks through (fork issue 347).
pub(crate) fn orphan_core_terminals(claimed: &[(String, String)]) -> Vec<UnclaimedCoreTerminal> {
    #[cfg(unix)]
    {
        core_backend::orphan_terminals(claimed)
    }
    #[cfg(not(unix))]
    {
        let _ = claimed;
        Vec::new()
    }
}

/// Hands herdr-max's spaces for the `herdr-app` document (an empty list
/// removes them) to the background writer (openspec/changes/core-spaces-doc,
/// D5). Without a core backend, nothing. Test builds reach it only from the
/// Unix live tests (D7).
#[cfg(any(unix, not(test)))]
pub(crate) fn publish_core_spaces(spaces: Vec<serde_json::Value>) {
    #[cfg(unix)]
    core_backend::spaces_doc::publish(spaces);
    #[cfg(not(unix))]
    let _ = spaces;
}

/// `[experimental] core_label_sync`: follow this session's core terminals for
/// `turn` and `herdr.seen`, as `AppEvent::CoreLabels` (openspec/changes/core-phase4,
/// D11). Turning it off stops the thread.
#[cfg(unix)]
pub(crate) fn set_core_label_sync(on: bool, events: mpsc::Sender<crate::events::AppEvent>) {
    core_backend::labels::set_enabled(on, events);
}

/// Hands one label write to the label thread; never blocks on core.
#[cfg(unix)]
pub(crate) fn write_core_label(label: LabelWrite) {
    core_backend::labels::write(label);
}

/// Hands the `herdr-max` document (`null` removes it) to its background
/// writer (openspec/changes/core-phase4, D4). Without a core backend, nothing.
#[cfg(any(unix, not(test)))]
pub(crate) fn publish_core_extras(document: serde_json::Value) {
    #[cfg(unix)]
    core_backend::spaces_doc::publish_extras(document);
    #[cfg(not(unix))]
    let _ = document;
}

/// A raw call on the server's core connection, for live tests of documents.
#[cfg(all(test, unix))]
pub(crate) fn core_call_for_test(
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    core_backend::spaces_doc::call_for_test(method, params).map_err(|err| err.to_string())
}

/// The `herdr.session` label of this herdr session's core terminals
/// (core-phase3 D5).
pub(crate) fn herdr_session_label() -> String {
    #[cfg(unix)]
    {
        core_backend::herdr_session_label()
    }
    #[cfg(not(unix))]
    {
        String::new()
    }
}

/// The herdr-core session this herdr session's new panes run in
/// (core-phase3 D5).
#[cfg(unix)]
pub(crate) fn core_session_name() -> String {
    core_backend::core_session_name()
}

/// Without a core backend there is no session, and no pane has a link.
#[cfg(not(unix))]
pub(crate) fn core_session_name() -> String {
    String::new()
}

/// What restoring a pane's saved core terminal found, when it did not attach
/// (core-phase3 D1b).
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoreAttachFailure {
    /// Core answered that the terminal is gone or finished.
    Gone,
    /// The address is live but labelled for another pane.
    NotOurs,
    /// The address is live with the pane's labels but shows another
    /// program than the link saved (fork issue 320): never attached, and
    /// never found again by the pane's search.
    Replaced,
    /// A machine's terminal core does not show as the pane's live or
    /// finished program while it has the machine connected (core-phase5
    /// D5). Never final: the pane waits and asks again.
    Missing,
    /// Core did not answer.
    Unreachable,
}

/// Why `PaneRuntime::reattach_core` failed. Anything that is not core's own
/// answer counts as unreachable, so the program is never taken for gone.
#[cfg(unix)]
pub(crate) fn core_attach_failure(err: &std::io::Error) -> CoreAttachFailure {
    match err
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<core_backend::ReattachError>())
    {
        Some(core_backend::ReattachError::Gone(_)) => CoreAttachFailure::Gone,
        Some(core_backend::ReattachError::NotOurs(_)) => CoreAttachFailure::NotOurs,
        Some(core_backend::ReattachError::Replaced(_)) => CoreAttachFailure::Replaced,
        Some(core_backend::ReattachError::Missing(_)) => CoreAttachFailure::Missing,
        Some(core_backend::ReattachError::Unreachable(_)) | None => CoreAttachFailure::Unreachable,
    }
}

/// What the known-session search found for a pane: live core terminals
/// labelled for it, and whether every session that may hold one answered
/// (security review M3, Sol H6).
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PaneCoreSearch {
    pub found: Vec<CoreTerminalLink>,
    pub complete: bool,
}

/// Live core terminals labelled for the pane `public_pane_id` in every core
/// session herdr knows and can reach without starting one (core-phase3 D1b,
/// the known-session search), for the pane whose saved terminal `link` did
/// not attach. Empty without a pane id: the session label alone would match
/// every pane.
///
/// Only a terminal that shows the run `link` saved counts (fork issue 320,
/// review P1): no pid or `herdr.launch` label the link knows differs. Any
/// other carrying the pane's labels (a stale run of the pane at another
/// address, or the replaced terminal at the saved one) is never found, so
/// never attached. What it finds keeps the link's identity, and its attach
/// checks it again on core's record. A link saved without its run compares
/// nothing here: its attach takes only the one terminal labelled for the
/// pane in its session (`StartedCore::reattach`).
#[cfg(unix)]
pub(crate) fn find_pane_core_terminals(
    link: &CoreTerminalLink,
    public_pane_id: Option<&str>,
) -> PaneCoreSearch {
    if public_pane_id.is_none() {
        return PaneCoreSearch {
            found: Vec::new(),
            complete: true,
        };
    }
    let sessions: Vec<_> = core_backend::known_sessions([link.session.as_str()])
        .into_iter()
        .map(|session| {
            let connector = core_backend::existing_session_connector(&session);
            (session, connector)
        })
        .collect();
    let search = core_backend::find_labelled_terminals(
        &sessions,
        &core_backend::pane_labels(public_pane_id),
    );
    let saved = CoreProgramRun {
        launch: link.launch.clone(),
        pid: link.program.map_or(0, |program| program.pid),
    };
    PaneCoreSearch {
        found: search
            .found
            .into_iter()
            .filter(|(_, _, record)| core_backend::shows_run(&saved, record))
            .map(|(session, address, _)| CoreTerminalLink {
                session,
                address,
                program: link.program,
                agent: link.agent,
                launch: link.launch.clone(),
                far_pid: None,
                machine_cwd: None,
            })
            .collect(),
        complete: search.unanswered.is_empty(),
    }
}

/// A core loss event for the guard (core-phase3 D3a): core panes were
/// suspended.
pub(crate) fn note_core_loss(now: std::time::Instant) {
    #[cfg(unix)]
    core_backend::note_core_loss(now);
    #[cfg(not(unix))]
    let _ = now;
}

/// Whether the core loss guard gave up on core (core-phase3 D3a).
pub(crate) fn core_gave_up() -> bool {
    #[cfg(unix)]
    {
        core_backend::gave_up()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// A config reload resets the core loss guard (core-phase3 D3a).
pub(crate) fn reset_core_loss_guard() {
    #[cfg(unix)]
    core_backend::reset_loss_guard();
}

/// Where the core backend reports that the guard gave up.
pub(crate) fn set_core_events(events: mpsc::Sender<crate::events::AppEvent>) {
    #[cfg(unix)]
    core_backend::set_events(events);
    #[cfg(not(unix))]
    let _ = events;
}

/// Whether a program spawned with `runtime` tries core first: not `Pty`
/// (no exclusion, the guard has not given up) and `runtime = "core"`.
pub(crate) fn starts_on_core(runtime: RuntimeChoice) -> bool {
    #[cfg(unix)]
    {
        !matches!(runtime, RuntimeChoice::Pty(_)) && core_backend::preferred()
    }
    #[cfg(not(unix))]
    {
        let _ = runtime;
        false
    }
}

/// Whether the primary core answers, starting it by D3's rule when it has
/// been down; blocks up to a connect and a start, so never on the server
/// loop.
pub(crate) fn primary_core_answers() -> bool {
    #[cfg(unix)]
    {
        core_backend::primary_answers()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Whether the core session `session` answers now, never starting it.
pub(crate) fn core_session_answers(session: &str) -> bool {
    #[cfg(unix)]
    {
        core_backend::existing_session_connector(session)().is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = session;
        false
    }
}

/// Whether the core session `session`, which saved panes wait for, answers
/// now. The primary is started once when it stays down (fork issue 639);
/// blocks as `primary_core_answers` does.
#[cfg(unix)]
pub(crate) fn waited_core_session_answers(session: &str) -> bool {
    core_backend::waited_session_connector(session)().is_ok()
}

pub(in crate::pane) struct PaneIoSink {
    /// Feeds the pane's terminal parser; called for every chunk read.
    pub on_read: ReadCallback,
    /// A core pane's backend resizes the grid here, in stream order, when
    /// core sends the terminal's size in its stream (fork issue 523); other
    /// backends never call it.
    #[cfg_attr(not(unix), allow(dead_code))] // only the Unix-only core backend calls it
    pub on_core_resize: Box<dyn FnMut(u16, u16) + Send>,
    /// Called once, after the wait is marked complete.
    pub on_exit: Box<dyn FnOnce(crate::platform::ChildExitReason) + Send>,
    /// A core pane's backend says when core stops answering (unix ms) and
    /// when it answers again (`None`); other backends never call it.
    #[cfg_attr(not(unix), allow(dead_code))] // only the Unix-only core backend calls it
    pub on_core_unreachable: Box<dyn FnMut(Option<u64>) + Send>,
}

pub(super) enum PaneIo {
    Actor(PtyIoActorHandle),
    /// The program runs in a herdr-core terminal (openspec/changes/core-backend).
    #[cfg(unix)]
    Core(core_backend::CorePaneIo),
    #[cfg(test)]
    TestChannel {
        sender: mpsc::Sender<Bytes>,
        resize_tx: watch::Sender<(u16, u16, u32, u32)>,
    },
}

/// Which backend new panes prefer (`[experimental] runtime`, core-backend D1).
/// On a platform without the core backend, `core` warns once and the PTY is used.
pub(crate) fn set_preferred_runtime(core: bool) {
    #[cfg(unix)]
    core_backend::set_preferred(core);
    #[cfg(not(unix))]
    if core {
        tracing::warn!("[experimental] runtime = \"core\" is Unix only; panes use the PTY");
    }
}

impl PaneIo {
    /// Starts `spec.command` as `runtime` says: on `Preferred`, a herdr-core
    /// terminal when `runtime = "core"` and core is usable, else a PTY (D1);
    /// on `Pty`, a PTY. The first time core cannot be used, `on_unavailable`
    /// gets the reason, for the server's one notice.
    pub(in crate::pane) fn spawn_preferred(
        pane_id: crate::layout::PaneId,
        runtime: RuntimeChoice,
        spec: SpawnSpec,
        sink: PaneIoSink,
        child_pid: &std::sync::atomic::AtomicU32,
        child_wait_completed: std::sync::Arc<std::sync::atomic::AtomicBool>,
        on_unavailable: impl FnOnce(String),
    ) -> std::io::Result<Self> {
        #[cfg(unix)]
        if let Some(machine) = spec.machine.as_ref() {
            return Self::spawn_on_machine(
                pane_id,
                &spec,
                machine,
                sink,
                child_pid,
                child_wait_completed,
            );
        }
        if let RuntimeChoice::Pty(reason) = runtime {
            tracing::debug!(pane = pane_id.raw(), ?reason, "pane starts on the PTY");
        }
        #[cfg(unix)]
        if starts_on_core(runtime) {
            let started =
                core_backend::core_spawn_from(pane_id, &spec.command, spec.rows, spec.cols)
                    .ok_or_else(|| {
                        core_backend::StartFailure::NotStarted(
                            core_backend::client::CoreError::Unavailable(
                                "the command has a non-UTF-8 argument, folder or variable".into(),
                            ),
                        )
                    })
                    .and_then(|spawn| {
                        let connector = core_backend::server_connector();
                        if runtime == RuntimeChoice::PreferredSoon && core_backend::ever_connected()
                        {
                            core_backend::soon::start(spawn, child_pid, connector)
                        } else {
                            core_backend::StartedCore::start(spawn, child_pid, connector)
                        }
                    });
            match started {
                Ok(started) => {
                    let PaneIoSink {
                        on_read,
                        on_core_resize,
                        on_exit,
                        on_core_unreachable,
                    } = sink;
                    return started
                        .into_pane_sized(
                            on_read,
                            on_core_resize,
                            on_exit,
                            on_core_unreachable,
                            child_wait_completed,
                        )
                        .map(PaneIo::Core);
                }
                Err(core_backend::StartFailure::NotStarted(err)) => {
                    if core_backend::note_unavailable(&err) {
                        on_unavailable(err.to_string());
                    }
                }
                Err(core_backend::StartFailure::TooSlow(err)) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!("{err}, so the pane was given up; try again in a moment"),
                    ));
                }
                // Core may run the program: the PTY would be a second copy
                // (security review M3, Sol H7).
                Err(core_backend::StartFailure::Unknown(err)) => {
                    tracing::warn!(
                        pane = pane_id.raw(),
                        err = %err,
                        "herdr-core may run this pane's program; not starting it on the PTY"
                    );
                    return Err(std::io::Error::other(format!(
                        "herdr-core may already run this program ({err}), so it was not started again; see `hc ls --label herdr.launch`"
                    )));
                }
            }
        }
        #[cfg(not(unix))]
        let _ = on_unavailable;
        Self::spawn(pane_id, spec, sink, child_pid, child_wait_completed)
    }

    /// Starts the program on a core machine (core-phase5 D5). Never falls
    /// back to the PTY: that would run it on this Mac while the caller asked
    /// for another. Whatever core says goes back as the error.
    #[cfg(unix)]
    fn spawn_on_machine(
        pane_id: crate::layout::PaneId,
        spec: &SpawnSpec,
        machine: &MachineSpawn,
        sink: PaneIoSink,
        child_pid: &std::sync::atomic::AtomicU32,
        child_wait_completed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> std::io::Result<Self> {
        let spawn =
            core_backend::machine_spawn_from(pane_id, &spec.command, machine, spec.rows, spec.cols)
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "argv must not be empty")
                })?;
        let started =
            core_backend::StartedCore::start(spawn, child_pid, core_backend::server_connector())
                .map_err(|failure| {
                    let err = match failure {
                        core_backend::StartFailure::NotStarted(err)
                        | core_backend::StartFailure::Unknown(err)
                        | core_backend::StartFailure::TooSlow(err) => err,
                    };
                    std::io::Error::other(format!(
                        "could not start the pane on {}: {err}",
                        machine.machine
                    ))
                })?;
        let PaneIoSink {
            on_read,
            on_core_resize,
            on_exit,
            on_core_unreachable,
        } = sink;
        started
            .into_pane_sized(
                on_read,
                on_core_resize,
                on_exit,
                on_core_unreachable,
                child_wait_completed,
            )
            .map(PaneIo::Core)
    }

    /// The machine a core pane runs on, `None` on this Mac.
    #[cfg(unix)]
    pub(super) fn core_machine(&self) -> Option<&crate::core_machine::MachineName> {
        match self {
            PaneIo::Core(core) => core.machine(),
            _ => None,
        }
    }

    /// The far size (rows, cols) of a terminal a view server attaches to
    /// next (core-phase5 D6), read just before its attach.
    #[cfg(unix)]
    pub(in crate::pane) fn view_far_size(address: &str) -> std::io::Result<(u16, u16)> {
        core_backend::view_far_size(&core_backend::view_connector(), address)
            .map_err(|err| std::io::Error::other(format!("could not view {address}: {err}")))
    }

    /// A view server's pane (core-phase5 D6): the far size its grid keeps.
    #[cfg(unix)]
    pub(super) fn view_size(&self) -> Option<(u16, u16)> {
        match self {
            PaneIo::Core(core) => core.view_size(),
            _ => None,
        }
    }

    /// A view server's pane takes the far size (D6, review M4); false for
    /// any other pane or a size over the view's budget.
    #[cfg(unix)]
    pub(super) fn follow_far_size(&self, rows: u16, cols: u16) -> bool {
        match self {
            PaneIo::Core(core) => core.follow_far_size(rows, cols),
            _ => false,
        }
    }

    /// Another viewer sized a core pane's terminal (rex-viewer D3): the grid
    /// size to take. `None` for a view, a PTY pane or an over-budget size.
    #[cfg(unix)]
    pub(super) fn follow_core_size(&self, rows: u16, cols: u16) -> Option<(u16, u16)> {
        match self {
            PaneIo::Core(core) => core.follow_core_size(rows, cols),
            _ => None,
        }
    }

    /// Core reported typing through another viewer (rex-viewer D7).
    #[cfg(unix)]
    pub(super) fn note_viewer_input(&self, draft: bool, at_ms: u64, draft_len: Option<u32>) {
        if let PaneIo::Core(core) = self {
            core.note_viewer_input(draft, at_ms, draft_len);
        }
    }

    /// Whether a typed send may go now, given what core says a person typed
    /// through another viewer (rex-viewer D7); `Clear` for a pane that is
    /// not a core pane. Asked once per send.
    #[cfg(unix)]
    pub(super) fn viewer_draft(&self) -> ViewerDraft {
        match self {
            PaneIo::Core(core) => core.viewer_draft(),
            _ => ViewerDraft::Clear,
        }
    }

    /// Herdr's own size while a core pane's grid follows another viewer's
    /// (fork issue 513); `None` otherwise.
    #[cfg(unix)]
    pub(super) fn own_size_while_following(&self) -> Option<(u16, u16)> {
        match self {
            PaneIo::Core(core) => core.own_size_while_following(),
            _ => None,
        }
    }

    /// A core pane whose grid takes its sizes from core's stream (fork issue
    /// 556).
    #[cfg(unix)]
    pub(super) fn sizes_in_stream(&self) -> Option<&core_backend::CorePaneIo> {
        match self {
            PaneIo::Core(core) if core.sizes_in_stream() => Some(core),
            _ => None,
        }
    }

    /// The grid size for herdr's rect, which a followed core size outranks
    /// while the rect is unchanged (rex-viewer D3).
    #[cfg(unix)]
    pub(super) fn grid_size_for_rect(&self, rows: u16, cols: u16) -> (u16, u16) {
        match self {
            PaneIo::Core(core) => core.grid_size_for_rect(rows, cols),
            _ => (rows, cols),
        }
    }

    /// A view server's pane whose far address holds another terminal now
    /// (review M3).
    #[cfg(unix)]
    pub(super) fn view_replaced(&self) -> bool {
        matches!(self, PaneIo::Core(core) if core.view_replaced())
    }

    /// The far program a view server's pane is bound to (review M3).
    #[cfg(unix)]
    pub(super) fn view_instance(&self) -> Option<crate::view::instance::FarInstance> {
        match self {
            PaneIo::Core(core) => core.view_instance(),
            _ => None,
        }
    }

    /// A view server's pane that sends no input.
    #[cfg(unix)]
    pub(super) fn view_read_only(&self) -> bool {
        matches!(self, PaneIo::Core(core) if core.view_read_only())
    }

    /// Attaches a view server's pane to the far terminal `address`
    /// (`<machine>/t7`) of the primary core, which is never started
    /// (core-phase5 D6).
    #[cfg(unix)]
    pub(in crate::pane) fn view_core(
        pane_id: crate::layout::PaneId,
        address: &str,
        size: (u16, u16),
        sink: PaneIoSink,
        child_wait_completed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> std::io::Result<Self> {
        let started = core_backend::StartedCore::view(
            pane_id,
            core_backend::core_session_name(),
            address.to_string(),
            size,
            core_backend::view_connector(),
        )
        .map_err(|failure| {
            let err = match failure {
                core_backend::StartFailure::NotStarted(err)
                | core_backend::StartFailure::Unknown(err)
                | core_backend::StartFailure::TooSlow(err) => err,
            };
            std::io::Error::other(format!("could not view {address}: {err}"))
        })?;
        let PaneIoSink {
            on_read,
            on_core_resize,
            on_exit,
            on_core_unreachable,
        } = sink;
        started
            .into_pane_sized(
                on_read,
                on_core_resize,
                on_exit,
                on_core_unreachable,
                child_wait_completed,
            )
            .map(PaneIo::Core)
    }

    /// Attaches to a program an earlier server left in herdr-core (D10
    /// "Arriving"), in the core session its link names, which is never
    /// started. Fails, without touching the terminal, when core does not
    /// answer, or the terminal is gone, finished or labelled for another pane;
    /// `core_attach_failure` tells which (core-phase3 D1b).
    #[cfg(unix)]
    // The reattach threads the pane's geometry, sink and pid slots, as spawn does.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::pane) fn reattach_core(
        pane_id: crate::layout::PaneId,
        link: &CoreTerminalLink,
        public_pane_id: Option<&str>,
        rows: u16,
        cols: u16,
        sink: PaneIoSink,
        child_pid: &std::sync::atomic::AtomicU32,
        child_wait_completed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> std::io::Result<Self> {
        let target = core_backend::CoreReattach {
            pane_id,
            session: link.session.clone(),
            address: link.address.clone(),
            labels: core_backend::pane_labels(public_pane_id),
            launch: link.launch.clone(),
            // A machine's pid is compared with the machine's record only.
            pid: match link.machine() {
                None => link.program.map_or(0, |program| program.pid),
                Some(_) => link.far_pid.unwrap_or(0),
            },
            rows,
            cols,
        };
        let started = core_backend::StartedCore::reattach(
            target,
            child_pid,
            core_backend::existing_session_connector(&link.session),
        )
        .map_err(std::io::Error::other)?;
        let PaneIoSink {
            on_read,
            on_core_resize,
            on_exit,
            on_core_unreachable,
        } = sink;
        started
            .into_pane_sized(
                on_read,
                on_core_resize,
                on_exit,
                on_core_unreachable,
                child_wait_completed,
            )
            .map(PaneIo::Core)
    }

    /// Whether the pane shows a herdr-core terminal (its own or a viewed one).
    pub(super) fn is_core_backed(&self) -> bool {
        match self {
            #[cfg(unix)]
            PaneIo::Core(_) => true,
            _ => false,
        }
    }

    /// The core terminal this pane shows, if it runs in herdr-core.
    pub(super) fn core_terminal(&self) -> Option<CoreTerminalLink> {
        match self {
            #[cfg(unix)]
            PaneIo::Core(core) => Some(core.link()),
            _ => None,
        }
    }

    /// The run of the core program this pane shows, if it runs in
    /// herdr-core (core-phase5 D7, #316).
    pub(super) fn core_run(&self) -> Option<CoreProgramRun> {
        match self {
            #[cfg(unix)]
            PaneIo::Core(core) => Some(core.run()),
            _ => None,
        }
    }

    /// Whether core shows this pane's terminal live now with the program
    /// `check` names, read on the pane's current connection (core-phase5
    /// D7, fork issue 317 M1). `Err` says why not.
    pub(super) fn check_core_run(&self, check: CoreRunCheck<'_>) -> Result<(), String> {
        match self {
            #[cfg(unix)]
            PaneIo::Core(core) => core.check_live_run(check),
            _ => Err(format!(
                "does not run in Herdr Core, so it shows no terminal {}",
                check.terminal
            )),
        }
    }

    /// A guarded close's end of the program (core-phase5 D7, fork issues
    /// 317 M1 and 321): core's live record shows the program `check` names,
    /// then it is killed through the same connection and its session swept,
    /// all before the pane leaves its layout. `Err` leaves the pane as it
    /// was; `Ok` means core confirmed the end, and the pane's drop kills and
    /// sweeps nothing again.
    pub(super) fn end_checked_core_program(
        &self,
        pane_id: crate::layout::PaneId,
        child_pid: u32,
        child_wait_completed: Option<&std::sync::atomic::AtomicBool>,
        check: CoreRunCheck<'_>,
    ) -> Result<(), GuardedEndRefusal> {
        match self {
            #[cfg(unix)]
            PaneIo::Core(core) => core_backend::end_checked_program(
                core,
                pane_id,
                child_pid,
                child_wait_completed,
                check,
            ),
            _ => {
                let _ = (pane_id, child_pid, child_wait_completed);
                Err(GuardedEndRefusal::Mismatch(format!(
                    "does not run in Herdr Core, so it shows no terminal {}",
                    check.terminal
                )))
            }
        }
    }

    /// Whether dropping a core pane leaves its program running, for the next
    /// server to attach to (D10). A PTY pane is unaffected: its program cannot
    /// outlive this server.
    pub(super) fn set_keep_core_terminal(&self, keep: bool) {
        #[cfg(unix)]
        if let PaneIo::Core(core) = self {
            core.set_keep_on_drop(keep);
        }
        #[cfg(not(unix))]
        let _ = keep;
    }

    /// Mirrors herdr's agent status into the pane's core terminal
    /// (openspec/changes/core-status-mirror). Other backends ignore it.
    pub(super) fn mirror_core_status(&self, record: CoreStatusRecord) {
        #[cfg(unix)]
        if let PaneIo::Core(core) = self {
            core.mirror_status(record);
        }
        #[cfg(not(unix))]
        let _ = record;
    }

    pub(super) fn shutdown(&self) {
        match self {
            PaneIo::Actor(actor) => actor.shutdown(),
            #[cfg(unix)]
            PaneIo::Core(core) => core.shutdown(),
            #[cfg(test)]
            PaneIo::TestChannel { .. } => {}
        }
    }

    #[cfg(unix)]
    pub(super) fn duplicate_handoff_fd(&self) -> std::io::Result<std::os::fd::RawFd> {
        match self {
            PaneIo::Actor(actor) => actor.duplicate_for_handoff(),
            #[cfg(unix)]
            PaneIo::Core(_) => Err(no_master_fd()),
            #[cfg(test)]
            PaneIo::TestChannel { .. } => Err(no_master_fd()),
        }
    }

    #[cfg(unix)]
    pub(super) fn foreground_process_group_id(&self) -> Option<u32> {
        match self {
            PaneIo::Actor(actor) => actor.foreground_process_group_id(),
            #[cfg(unix)]
            PaneIo::Core(_) => None,
            #[cfg(test)]
            PaneIo::TestChannel { .. } => None,
        }
    }

    #[cfg(unix)]
    pub(super) fn begin_handoff(&self, timeout: std::time::Duration) -> std::io::Result<()> {
        match self {
            PaneIo::Actor(actor) => actor.begin_handoff(timeout),
            #[cfg(unix)]
            PaneIo::Core(_) => Ok(()),
            #[cfg(test)]
            PaneIo::TestChannel { .. } => Ok(()),
        }
    }

    #[cfg(unix)]
    pub(super) fn set_handoff_paused(&self, paused: bool) -> std::io::Result<()> {
        match self {
            PaneIo::Actor(actor) => {
                if paused {
                    actor.begin_handoff(std::time::Duration::from_secs(1))
                } else {
                    actor.rollback_handoff()
                }
            }
            #[cfg(unix)]
            PaneIo::Core(_) => Ok(()),
            #[cfg(test)]
            PaneIo::TestChannel { .. } => Ok(()),
        }
    }

    #[cfg(unix)]
    pub(super) fn release_after_commit(&self) -> std::io::Result<()> {
        match self {
            PaneIo::Actor(actor) => actor.release_after_commit(),
            #[cfg(unix)]
            PaneIo::Core(_) => Ok(()),
            #[cfg(test)]
            PaneIo::TestChannel { .. } => Ok(()),
        }
    }

    pub(super) fn resize(
        &self,
        rows: u16,
        cols: u16,
        cell_width_px: u32,
        cell_height_px: u32,
        terminal_responses: Vec<Bytes>,
    ) {
        match self {
            PaneIo::Actor(actor) => {
                actor.resize(
                    rows,
                    cols,
                    cell_width_px,
                    cell_height_px,
                    terminal_responses,
                );
            }
            #[cfg(unix)]
            PaneIo::Core(core) => core.resize(
                rows,
                cols,
                cell_width_px,
                cell_height_px,
                terminal_responses,
            ),
            #[cfg(test)]
            PaneIo::TestChannel { resize_tx, .. } => {
                let _ = resize_tx.send((rows, cols, cell_width_px, cell_height_px));
            }
        }
    }

    #[cfg(unix)]
    pub(super) fn nudge_child_redraw_after_handoff(
        &self,
        rows: u16,
        cols: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) {
        match self {
            PaneIo::Actor(actor) => {
                actor.nudge_child_redraw_after_handoff(rows, cols, cell_width_px, cell_height_px);
            }
            #[cfg(unix)]
            PaneIo::Core(_) => {}
            #[cfg(test)]
            PaneIo::TestChannel { .. } => {}
        }
    }

    /// Makes the program repaint on request (fork issue 522): a PTY shrinks
    /// by a row and back, and so does a core terminal, through core.
    #[cfg(unix)]
    pub(super) fn nudge_child_redraw(
        &self,
        rows: u16,
        cols: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) {
        match self {
            PaneIo::Actor(actor) => {
                actor.nudge_child_redraw_after_handoff(rows, cols, cell_width_px, cell_height_px);
            }
            PaneIo::Core(core) => core.nudge_child_redraw(),
            #[cfg(test)]
            PaneIo::TestChannel { .. } => {}
        }
    }

    pub(super) fn try_send_bytes(
        &self,
        bytes: Bytes,
    ) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        match self {
            PaneIo::Actor(actor) => actor.try_write_user_input(bytes),
            #[cfg(unix)]
            PaneIo::Core(core) => core.try_send_bytes(bytes),
            #[cfg(test)]
            PaneIo::TestChannel { sender, .. } => sender.try_send(bytes),
        }
    }

    pub(super) fn write_terminal_response(&self, response: impl FnOnce() -> Option<Bytes>) {
        match self {
            PaneIo::Actor(actor) => actor.write_terminal_response(response),
            #[cfg(unix)]
            PaneIo::Core(core) => core.write_terminal_response(response),
            #[cfg(test)]
            PaneIo::TestChannel { sender, .. } => {
                if let Some(bytes) = response() {
                    let _ = sender.try_send(bytes);
                }
            }
        }
    }

    /// Queues a text and its Enter, with a check the writer runs right
    /// before the Enter (fork issue 514).
    pub(super) fn queue_user_input_submission_gated(
        &self,
        text: Bytes,
        enter: Bytes,
        delay: std::time::Duration,
        deadline: Option<std::time::Instant>,
        gate: Option<crate::pty::SubmitGate>,
    ) -> std::io::Result<std::sync::mpsc::Receiver<std::io::Result<()>>> {
        match self {
            PaneIo::Actor(actor) => {
                #[cfg(windows)]
                return actor.queue_user_input_submission_gated(text, enter, delay, deadline, gate);
                #[cfg(unix)]
                {
                    let _ = deadline;
                    actor.queue_user_input_submission_gated(text, enter, delay, gate)
                }
            }
            #[cfg(unix)]
            PaneIo::Core(core) => {
                let _ = deadline;
                core.queue_user_input_submission_gated(text, enter, delay, gate)
            }
            #[cfg(test)]
            PaneIo::TestChannel { sender, .. } => {
                let _ = deadline;
                let sender = sender.clone();
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let result = sender
                        .try_send(text)
                        .map_err(std::io::Error::other)
                        .and_then(|()| {
                            std::thread::sleep(delay);
                            if let Some(gate) = &gate {
                                gate()?;
                            }
                            sender.try_send(enter).map_err(std::io::Error::other)
                        });
                    let _ = reply_tx.send(result);
                });
                Ok(reply_rx)
            }
        }
    }

    /// Ends the pane's program and everything in its session. Callers stop
    /// I/O first (`shutdown`); a pane preserved for a handoff never calls it.
    /// `Some` names a herdr-core program core did not confirm ended.
    pub(super) fn terminate_session(
        &self,
        pane_id: crate::layout::PaneId,
        child_pid: u32,
        child_wait_completed: Option<&std::sync::atomic::AtomicBool>,
    ) -> Option<UnendedCoreProgram> {
        match self {
            PaneIo::Actor(_) => {
                pty::shutdown_pane_processes(pane_id, child_pid, child_wait_completed);
                None
            }
            #[cfg(unix)]
            PaneIo::Core(core) => {
                core_backend::terminate_session(core, pane_id, child_pid, child_wait_completed)
            }
            #[cfg(test)]
            PaneIo::TestChannel { .. } => {
                pty::shutdown_pane_processes(pane_id, child_pid, child_wait_completed);
                None
            }
        }
    }

    /// Labels a core pane's terminal for the pane's public id now (fork
    /// issue 347). No effect on any other pane.
    pub(super) fn relabel_core_pane_id(&self, public_pane_id: &str) {
        #[cfg(unix)]
        if let PaneIo::Core(core) = self {
            core.relabel_pane_id(public_pane_id);
        }
        #[cfg(not(unix))]
        let _ = public_pane_id;
    }

    /// Ends the pane's program for the idle move (core-phase3 D9) with its
    /// I/O still attached: a core pane only once `terminal.kill` confirms it
    /// ended. On `Err` herdr swept nothing; whether core may have ended the
    /// program anyway is in the error.
    pub(super) fn end_program_for_move(
        &self,
        pane_id: crate::layout::PaneId,
        child_pid: u32,
        child_wait_completed: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), UnconfirmedKill> {
        match self {
            PaneIo::Actor(_) => {
                pty::shutdown_pane_processes(pane_id, child_pid, child_wait_completed);
                Ok(())
            }
            #[cfg(unix)]
            PaneIo::Core(core) => {
                core_backend::end_program_confirmed(core, pane_id, child_pid, child_wait_completed)
                    .map_err(|outcome| UnconfirmedKill {
                        maybe_ended: outcome.maybe_ended(),
                        reason: outcome.to_string(),
                    })
            }
            #[cfg(test)]
            PaneIo::TestChannel { .. } => {
                pty::shutdown_pane_processes(pane_id, child_pid, child_wait_completed);
                Ok(())
            }
        }
    }

    /// Preflight a complete API command without changing input queue semantics.
    pub(super) fn validate_input_submission(&self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            #[cfg(unix)]
            PaneIo::Actor(actor) => actor.validate_input_submission(bytes),
            #[cfg(windows)]
            PaneIo::Actor(_) => {
                let _ = bytes;
                Ok(())
            }
            #[cfg(unix)]
            PaneIo::Core(_) => Ok(()),
            #[cfg(test)]
            PaneIo::TestChannel { .. } => Ok(()),
        }
    }
}

/// Why the idle move's kill was not confirmed (core-phase3 D9).
// Only a herdr-core answer leaves a kill unconfirmed, and core is Unix only.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct UnconfirmedKill {
    /// What core said, or why it did not answer.
    pub reason: String,
    /// Core did not answer, so it may have ended the program anyway: the
    /// pane can no longer be left as it was (fork issue 301).
    pub maybe_ended: bool,
}

/// The answer a backend without a PTY master fd gives to a handoff by fd
/// (runtime-seam design D4). Phase 3 matches on this kind to hand such a pane
/// over another way.
#[cfg(unix)]
fn no_master_fd() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "this pane backend has no PTY master fd",
    )
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;

    // core-phase5 D4: a link names its machine by the one address parser,
    // so a malformed address is no machine rather than its first part.
    #[test]
    fn a_link_names_its_machine_only_for_an_address_that_parses() {
        let machine = |address: &str| {
            CoreTerminalLink {
                agent: None,
                session: "herdr".into(),
                address: address.into(),
                program: None,
                launch: None,
                far_pid: None,
                machine_cwd: None,
            }
            .machine()
        };
        assert_eq!(machine("loop/t7").as_deref(), Some("loop"));
        assert_eq!(machine("t7"), None);
        assert_eq!(machine("loop/n/t7"), None);
        assert_eq!(machine("/t7"), None);
        assert_eq!(machine("loop/"), None);
    }

    // Rex viewer D7: the terminal's address on its own machine's core, only
    // for an address that parses as a machine's.
    #[test]
    fn a_link_names_its_machine_address_only_for_a_machines_terminal() {
        let machine_address = |address: &str| {
            CoreTerminalLink {
                agent: None,
                session: "herdr".into(),
                address: address.into(),
                program: None,
                launch: None,
                far_pid: None,
                machine_cwd: None,
            }
            .machine_address()
        };
        assert_eq!(machine_address("vm/t3").as_deref(), Some("t3"));
        assert_eq!(machine_address("t3"), None);
        assert_eq!(machine_address("vm/n/t3"), None);
        assert_eq!(machine_address("vm/"), None);
    }

    #[test]
    fn a_backend_without_a_master_fd_refuses_a_handoff_by_fd_as_unsupported() {
        let (sender, _receiver) = mpsc::channel(1);
        let (resize_tx, _resize_rx) = watch::channel((24, 80, 0, 0));
        let io = PaneIo::TestChannel { sender, resize_tx };

        let err = io.duplicate_handoff_fd().expect_err("no fd to hand off");

        assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
    }

    // A pane on the core backend has no PTY master in this process: a live
    // handoff refuses its fd as unsupported, reports no foreground group and
    // treats begin/pause/release as no-ops, because core keeps the PTY across
    // the handoff. Driven through a real core pane on a fake core, not the
    // `TestChannel` stand-in.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_core_pane_has_no_master_fd_and_its_handoff_steps_are_no_ops() {
        let core = FakeCore::start();
        std::env::set_var("HC_SOCKET", &core.socket);
        set_preferred_runtime(true);
        let (events, _events_rx) = mpsc::channel(64);
        let runtime = super::super::PaneRuntime::spawn_argv_command(
            crate::layout::PaneId::alloc(),
            24,
            80,
            std::env::temp_dir(),
            &["/bin/sh".to_string()],
            &super::super::PaneLaunchEnv::default(),
            super::super::AgentDetection::Disabled,
            super::super::RuntimeChoice::Preferred,
            0,
            crate::terminal_theme::TerminalTheme::default(),
            None,
            events,
            std::sync::Arc::new(tokio::sync::Notify::new()),
            std::sync::Arc::new(crate::render_signal::RenderSignal::new()),
        )
        .expect("spawn a pane on the fake core");
        assert!(
            matches!(runtime.io, PaneIo::Core(_)),
            "the pane runs on the core backend"
        );

        let err = runtime
            .io
            .duplicate_handoff_fd()
            .expect_err("a core pane has no fd to hand off");
        assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
        assert_eq!(runtime.io.foreground_process_group_id(), None);
        runtime
            .io
            .begin_handoff(std::time::Duration::from_secs(1))
            .expect("begin is a no-op on core");
        runtime
            .io
            .set_handoff_paused(true)
            .expect("pause is a no-op on core");
        runtime
            .io
            .set_handoff_paused(false)
            .expect("resume is a no-op on core");
        runtime
            .io
            .release_after_commit()
            .expect("release is a no-op on core");
        runtime.shutdown();
    }
}

/// A pane runtime whose backend is an existing PTY actor, for tests that drive
/// the actor themselves.
#[cfg(all(test, unix))]
impl super::PaneRuntime {
    pub(crate) fn test_with_actor(actor: PtyIoActorHandle) -> Self {
        let (mut runtime, _) = Self::test_with_channel(80, 24);
        runtime.io = PaneIo::Actor(actor);
        runtime
    }
}

/// A close-on-exec duplicate of a test PTY's master fd, as a live handoff
/// delivers one to the replacement server.
#[cfg(all(test, unix))]
pub(in crate::pane) fn test_dup_master_fd(pair: &portable_pty::PtyPair) -> std::os::fd::RawFd {
    let master_fd = pair
        .master
        .as_raw_fd()
        .expect("pty master fd is available in tests");
    crate::pty::fd::duplicate_cloexec_fd(master_fd).expect("dup master fd")
}
