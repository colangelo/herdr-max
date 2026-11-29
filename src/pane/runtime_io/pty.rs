//! The PTY backend behind `PaneIo`: the `portable_pty` spawn, child wait
//! and I/O actor.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use tracing::{error, info, warn};

use super::{PaneIo, PaneIoSink, SpawnSpec};
use crate::layout::PaneId;
use crate::pty::actor::{PtyIoActor, PtyIoActorConfig};

/// How long a handed-off job pane whose terminal closed waits for its
/// keeper's exit report; the keeper reports as soon as its program ends.
#[cfg(unix)]
const ADOPTED_JOB_EXIT_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

impl PaneIo {
    /// Starts `spec.command` on a new PTY. The order is load-bearing
    /// (runtime-seam roundtable F1, F2): the shell pid is published before the
    /// reader starts, so the first chunk is parsed with it, and the child wait
    /// starts before the reader, as it always has.
    pub(in crate::pane) fn spawn(
        pane_id: PaneId,
        spec: SpawnSpec,
        sink: PaneIoSink,
        child_pid: &AtomicU32,
        child_wait_completed: Arc<AtomicBool>,
    ) -> std::io::Result<Self> {
        let SpawnSpec {
            rows,
            cols,
            command,
            spawn_error_message,
            ..
        } = spec;
        let PaneIoSink {
            on_read, on_exit, ..
        } = sink;
        let spawned = crate::pty::backend::spawn_with_portable_pty(rows, cols, command)
            .inspect_err(|err| error!(pane = pane_id.raw(), err = %err, "{spawn_error_message}"))?;

        let child = spawned.child;
        if let Some(pid) = child.process_id() {
            child_pid.store(pid, Ordering::Release);
            crate::logging::pane_spawned(pane_id.raw(), pid);
        }
        // An async wait (a pidfd on Linux), so a session with 500+ panes does
        // not hold one blocking-pool thread per shell (upstream #6107).
        tokio::spawn(async move {
            let exit_reason = match crate::pty::backend::wait_for_child(child).await {
                Ok(status) => {
                    let exit_reason = crate::platform::classify_child_exit(&status);
                    let status_text = format!("{status:?}");
                    crate::logging::pane_exited(pane_id.raw(), &status_text);
                    exit_reason
                }
                Err(e) => {
                    crate::logging::pane_exit_failed(pane_id.raw(), &e.to_string());
                    crate::platform::ChildExitReason::WaitFailed
                }
            };
            child_wait_completed.store(true, Ordering::Release);
            on_exit(exit_reason);
        });

        Ok(PaneIo::Actor(PtyIoActor::spawn(PtyIoActorConfig {
            pane_id: pane_id.raw(),
            #[cfg(unix)]
            master_fd: spawned.master_fd,
            #[cfg(windows)]
            master: spawned.master,
            initially_quiesced: false,
            on_read,
            on_reader_exit: None,
        })?))
    }

    /// Takes over a PTY whose master fd came from a live handoff. The reader
    /// starts quiesced, as the handoff protocol expects. There is no child
    /// handle, so the exit is reported when the reader ends: as the status the
    /// pane's keeper job reports (`job_exit`), or else as `Handoff`, with a
    /// warning that says what is known of `child_pid` (fork issue 323).
    #[cfg(unix)]
    pub(in crate::pane) fn adopt_handoff_fd(
        pane_id: PaneId,
        master_fd: std::os::fd::OwnedFd,
        sink: PaneIoSink,
        job_exit: Option<crate::platform::AdoptedPaneExit>,
        child_pid: u32,
    ) -> std::io::Result<Self> {
        let PaneIoSink {
            on_read, on_exit, ..
        } = sink;
        let adopted = AdoptedProgram::at_handoff(
            child_pid,
            crate::platform::process_start,
            crate::platform::parent_pid,
        );
        Ok(PaneIo::Actor(PtyIoActor::spawn(PtyIoActorConfig {
            pane_id: pane_id.raw(),
            master_fd,
            initially_quiesced: true,
            on_read,
            on_reader_exit: Some(Box::new(move || {
                let reported = job_exit.and_then(|wait| wait(ADOPTED_JOB_EXIT_GRACE));
                let exit_reason = match reported {
                    Some(status) => {
                        crate::logging::pane_exited(pane_id.raw(), &format!("{status:?}"));
                        crate::platform::classify_child_exit(&status)
                    }
                    None => {
                        let (program, launcher) = adopted.now(crate::platform::process_start);
                        crate::logging::pane_exit_unreported(
                            pane_id.raw(),
                            adopted.pid,
                            program.as_str(),
                            adopted.launcher_pid,
                            launcher.as_str(),
                        );
                        crate::platform::ChildExitReason::Handoff
                    }
                };
                on_exit(exit_reason)
            })),
        })?))
    }
}

/// A handed-off pane's program as the replacement server found it, for the
/// warning its unreported end raises (fork issue 323). Nothing reports how
/// such a program ends: the macOS pane anchor that started it reports to the
/// server it started it for. Whether the program and its launcher still run
/// when the terminal closes tells the causes apart: a program that ended by
/// itself leaves its launcher running, one killed with it does not, and a
/// program that still runs means the reader failed, not the program.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AdoptedProgram {
    pid: u32,
    program: Option<crate::platform::ProgramIdentity>,
    /// Its parent at the handoff: the pane anchor, or launchd (1) once that
    /// is gone; 0 when unknown.
    launcher_pid: u32,
    launcher: Option<crate::platform::ProgramIdentity>,
}

#[cfg(unix)]
impl AdoptedProgram {
    fn at_handoff(
        pid: u32,
        lookup: crate::platform::StartTokenLookup,
        parent_of: fn(u32) -> Option<u32>,
    ) -> Self {
        let program = crate::platform::ProgramIdentity::of(pid, lookup);
        let launcher_pid = program.and_then(|_| parent_of(pid)).unwrap_or(0);
        // launchd is no launcher of its own: the program was orphaned already.
        let launcher = (launcher_pid > 1)
            .then(|| crate::platform::ProgramIdentity::of(launcher_pid, lookup))
            .flatten();
        Self {
            pid,
            program,
            launcher_pid,
            launcher,
        }
    }

    /// Whether the program and its launcher still run.
    fn now(
        &self,
        lookup: crate::platform::StartTokenLookup,
    ) -> (
        crate::platform::ProgramLiveness,
        crate::platform::ProgramLiveness,
    ) {
        (
            crate::platform::ProgramIdentity::liveness(self.program, lookup),
            crate::platform::ProgramIdentity::liveness(self.launcher, lookup),
        )
    }
}

/// Ends a pane's process session: hangup, then terminate, then kill, each
/// followed by up to 250 ms for every process to go. Unchanged from before the
/// seam; `PaneIo::terminate_session` calls it.
fn process_alive_for_shutdown(
    pid: u32,
    child_pid: u32,
    child_wait_completed: bool,
    process_exists: impl FnOnce(u32) -> bool,
) -> bool {
    if pid == child_pid && child_wait_completed {
        return false;
    }
    process_exists(pid)
}

fn wait_for_processes_to_exit(
    pids: &[u32],
    child_pid: u32,
    child_wait_completed: Option<&AtomicBool>,
    timeout: std::time::Duration,
) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let child_wait_completed =
            child_wait_completed.is_some_and(|flag| flag.load(Ordering::Acquire));
        if pids.iter().all(|pid| {
            !process_alive_for_shutdown(
                *pid,
                child_pid,
                child_wait_completed,
                crate::platform::process_exists,
            )
        }) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

pub(super) fn shutdown_pane_processes(
    pane_id: PaneId,
    child_pid: u32,
    child_wait_completed: Option<&AtomicBool>,
) {
    let listed = session_pids(child_pid, child_wait_completed);
    signal_session(pane_id, child_pid, &listed, child_wait_completed);
}

/// How a close reads the process table. Tests pass a fake one.
#[derive(Clone, Copy)]
struct SessionProbe {
    exists: fn(u32) -> bool,
    /// The processes in the session of a pid.
    members: fn(u32) -> Vec<u32>,
    /// The session a pid is in.
    #[cfg(unix)]
    session_of: fn(u32) -> Option<u32>,
    start: crate::platform::StartTokenLookup,
}

impl SessionProbe {
    fn live() -> Self {
        Self {
            exists: crate::platform::process_exists,
            members: crate::platform::session_processes,
            #[cfg(unix)]
            session_of: crate::platform::process_session,
            start: crate::platform::process_start,
        }
    }
}

/// A pane's session as it was listed, before anything ended its leader
/// (fork issue 409): the session's id and each process with its start token.
/// Once the leader is gone its session can no longer be read through it, so
/// every signal is checked against this record instead: a pid freed and
/// reused after the listing is never signalled, whether the leader still
/// runs or not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ListedSession {
    /// `None` when the session could not be read: then nothing is listed.
    #[cfg(unix)]
    session: Option<u32>,
    processes: Vec<crate::platform::ProgramIdentity>,
}

impl ListedSession {
    pub(super) fn is_empty(&self) -> bool {
        self.processes.is_empty()
    }

    /// The listed processes that are still the ones listed: the same start
    /// token, and on unix the same session. A process either check cannot
    /// confirm is left alone.
    fn still_listed(&self, probe: SessionProbe) -> Vec<u32> {
        self.processes
            .iter()
            .filter(|process| {
                crate::platform::ProgramIdentity::liveness(Some(**process), probe.start)
                    == crate::platform::ProgramLiveness::Runs
                    && self.in_session(process.pid, probe)
            })
            .map(|process| process.pid)
            .collect()
    }

    #[cfg(unix)]
    fn in_session(&self, pid: u32, probe: SessionProbe) -> bool {
        self.session
            .is_some_and(|session| (probe.session_of)(pid) == Some(session))
    }

    // Windows has no process sessions: the start token alone tells the
    // listed process from a later one with its pid.
    #[cfg(not(unix))]
    fn in_session(&self, _pid: u32, _probe: SessionProbe) -> bool {
        true
    }
}

/// The program's session, the program included, to end on close. Taken before
/// anything ends the session leader: once it is gone, its session can no
/// longer be looked up.
pub(super) fn session_pids(
    child_pid: u32,
    child_wait_completed: Option<&AtomicBool>,
) -> ListedSession {
    let exited = child_wait_completed.is_some_and(|done| done.load(Ordering::Acquire));
    list_session(child_pid, exited, SessionProbe::live())
}

/// The sweep's targets (`sweep_targets`), each recorded with its start token
/// and, on unix, checked to be in the leader's session; nothing when that
/// session cannot be read. The session is read before the members, and each
/// member's session after its token, so a pid reused in between is either
/// left out or recorded with a token the new process does not have.
fn list_session(child_pid: u32, exited: bool, probe: SessionProbe) -> ListedSession {
    #[cfg(unix)]
    let Some(session) = (probe.session_of)(child_pid) else {
        return ListedSession::default();
    };
    let mut listed = ListedSession {
        #[cfg(unix)]
        session: Some(session),
        processes: Vec::new(),
    };
    listed.processes = sweep_targets(child_pid, exited, probe.exists, probe.members)
        .into_iter()
        .filter_map(|pid| crate::platform::ProgramIdentity::of(pid, probe.start))
        .filter(|process| listed.in_session(process.pid, probe))
        .collect();
    listed
}

/// Whether `pid` may be signalled at all: never 0 or 1, and never a value that
/// becomes negative as a `pid_t`, which `kill` reads as a process group.
pub(super) fn signallable(pid: u32) -> bool {
    pid > 1 && pid <= i32::MAX as u32
}

/// Which processes a close signals (security review M2). Once the program has
/// exited its pid is free for reuse: a process that has it now is a stranger,
/// and looking its session up would sweep the stranger's session. So an exited
/// program's close signals nothing. While it runs, the pid is ours: its session,
/// or the program alone when the session cannot be listed.
fn sweep_targets(
    child_pid: u32,
    exited: bool,
    pid_exists: impl Fn(u32) -> bool,
    session_of: impl Fn(u32) -> Vec<u32>,
) -> Vec<u32> {
    if !signallable(child_pid) || exited {
        return Vec::new();
    }
    let mut pids: Vec<u32> = session_of(child_pid)
        .into_iter()
        .filter(|pid| signallable(*pid))
        .collect();
    if pids.is_empty() && pid_exists(child_pid) {
        pids.push(child_pid);
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// How a sweep of a listed session ended.
#[derive(Debug, PartialEq, Eq)]
enum SweepEnd {
    /// Every target was gone after this signal.
    Gone(crate::platform::Signal),
    /// No listed process was still the one listed, so nothing was left to signal.
    NoneLeft,
    /// These were still alive after the kill.
    Alive(Vec<u32>),
}

/// Hangup, then terminate, then kill the listed session, stopping as soon as
/// all are gone.
pub(super) fn signal_session(
    pane_id: PaneId,
    child_pid: u32,
    listed: &ListedSession,
    child_wait_completed: Option<&AtomicBool>,
) {
    if listed.is_empty() {
        return;
    }
    let end = sweep_listed(
        listed,
        SessionProbe::live(),
        crate::platform::signal_processes,
        |pids, grace| wait_for_processes_to_exit(pids, child_pid, child_wait_completed, grace),
    );
    match end {
        SweepEnd::Gone(signal) => info!(
            pane = pane_id.raw(),
            pid = child_pid,
            ?signal,
            "pane session terminated"
        ),
        SweepEnd::NoneLeft => {}
        SweepEnd::Alive(pids) => warn!(
            pane = pane_id.raw(),
            pid = child_pid,
            pids = ?pids,
            "pane session still alive after forced shutdown"
        ),
    }
}

/// The stages of `signal_session`. Before each signal, the targets are the
/// listed processes that are still the ones listed (`still_listed`), read
/// again, so a pid freed and reused before or between stages is left alone.
fn sweep_listed(
    listed: &ListedSession,
    probe: SessionProbe,
    mut signal: impl FnMut(&[u32], crate::platform::Signal),
    mut all_gone: impl FnMut(&[u32], std::time::Duration) -> bool,
) -> SweepEnd {
    let grace = std::time::Duration::from_millis(250);
    let mut alive = Vec::new();
    for stage in [
        crate::platform::Signal::Hangup,
        crate::platform::Signal::Terminate,
        crate::platform::Signal::Kill,
    ] {
        let pids = listed.still_listed(probe);
        if pids.is_empty() {
            return SweepEnd::NoneLeft;
        }
        signal(&pids, stage);
        if all_gone(&pids, grace) {
            return SweepEnd::Gone(stage);
        }
        alive = pids;
    }
    SweepEnd::Alive(alive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    mod adopted_program {
        use super::super::AdoptedProgram;
        use crate::platform::{ProcessStart, ProgramLiveness};

        // A process table with a program (pid 500, started at 1) and its
        // anchor (pid 400, started at 2).
        fn both_run(pid: u32) -> ProcessStart {
            match pid {
                500 => ProcessStart::Started(1),
                400 => ProcessStart::Started(2),
                _ => ProcessStart::NoSuchProcess,
            }
        }
        fn anchor_only(pid: u32) -> ProcessStart {
            ProcessStart::table((pid == 400).then_some(2))
        }
        fn program_only(pid: u32) -> ProcessStart {
            ProcessStart::table((pid == 500).then_some(1))
        }
        fn neither(_: u32) -> ProcessStart {
            ProcessStart::NoSuchProcess
        }
        fn reused(pid: u32) -> ProcessStart {
            ProcessStart::table([500, 400].contains(&pid).then_some(99))
        }
        fn anchored(_: u32) -> Option<u32> {
            Some(400)
        }
        fn orphaned(_: u32) -> Option<u32> {
            Some(1)
        }

        // Fork issue 323: the end of a handed-off anchored program says
        // which of the two went first.
        #[test]
        fn an_unreported_end_tells_the_program_from_its_anchor() {
            let adopted = AdoptedProgram::at_handoff(500, both_run, anchored);
            assert_eq!(adopted.launcher_pid, 400);
            assert_eq!(
                adopted.now(anchor_only),
                (ProgramLiveness::Gone, ProgramLiveness::Runs),
                "the program ended by itself"
            );
            assert_eq!(
                adopted.now(neither),
                (ProgramLiveness::Gone, ProgramLiveness::Gone),
                "the program ended with its anchor"
            );
            assert_eq!(
                adopted.now(program_only),
                (ProgramLiveness::Runs, ProgramLiveness::Gone),
                "the reader failed, not the program"
            );
            assert_eq!(
                adopted.now(reused),
                (ProgramLiveness::Gone, ProgramLiveness::Gone),
                "a reused pid is not the process"
            );
        }

        #[test]
        fn an_orphaned_or_unknown_program_has_no_launcher_to_ask() {
            let adopted = AdoptedProgram::at_handoff(500, both_run, orphaned);
            assert_eq!(adopted.launcher_pid, 1);
            assert_eq!(adopted.now(both_run).1, ProgramLiveness::Unknown);

            let unknown = AdoptedProgram::at_handoff(0, both_run, anchored);
            assert_eq!(unknown.launcher_pid, 0);
            assert_eq!(
                unknown.now(both_run),
                (ProgramLiveness::Unknown, ProgramLiveness::Unknown)
            );
        }
    }

    // Security review M2: an exited program's pid may belong to a stranger.
    #[test]
    fn closing_an_exited_program_signals_nothing_even_if_its_pid_is_reused() {
        let stranger_session = |_| vec![4242, 4243];
        assert!(sweep_targets(4242, true, |_| true, stranger_session).is_empty());
        assert!(sweep_targets(4242, true, |_| false, |_| Vec::new()).is_empty());
    }

    #[test]
    fn closing_a_running_program_signals_its_session_or_the_program_alone() {
        assert_eq!(
            sweep_targets(500, false, |_| true, |_| vec![502, 500, 501]),
            vec![500, 501, 502]
        );
        assert_eq!(
            sweep_targets(500, false, |_| true, |_| Vec::new()),
            vec![500]
        );
        assert!(
            sweep_targets(500, false, |_| false, |_| Vec::new()).is_empty(),
            "a program already gone is not guessed at"
        );
    }

    #[test]
    fn pids_that_kill_would_misread_are_never_signalled() {
        assert!(!signallable(0));
        assert!(!signallable(1), "init or launchd");
        assert!(
            !signallable(i32::MAX as u32 + 1),
            "a negative pid_t is a group"
        );
        assert!(signallable(4242));
        assert_eq!(
            sweep_targets(500, false, |_| true, |_| vec![0, 1, u32::MAX, 501]),
            vec![501]
        );
        assert!(sweep_targets(u32::MAX, false, |_| true, |_| vec![7]).is_empty());
    }

    #[test]
    fn shutdown_liveness_treats_reaped_direct_child_as_gone() {
        assert!(!process_alive_for_shutdown(42, 42, true, |_| true));
    }

    #[test]
    fn shutdown_liveness_keeps_unreaped_direct_child_alive() {
        assert!(process_alive_for_shutdown(42, 42, false, |_| true));
    }

    #[test]
    fn shutdown_liveness_keeps_other_session_processes_alive() {
        assert!(process_alive_for_shutdown(43, 42, true, |_| true));
    }

    #[test]
    fn shutdown_liveness_treats_missing_process_as_gone() {
        assert!(!process_alive_for_shutdown(43, 42, false, |_| false));
    }
}
