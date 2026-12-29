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
    // A shell is gone within a few ms, and the caller waits here.
    let mut pause = std::time::Duration::from_millis(1);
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
        std::thread::sleep(pause);
        pause = (pause * 2).min(std::time::Duration::from_millis(20));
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
    /// Now, as a start token, where a token can be compared with it
    /// (`crate::platform::start_token_now`).
    listed_at: fn() -> Option<u64>,
}

impl SessionProbe {
    fn live() -> Self {
        Self {
            exists: crate::platform::process_exists,
            members: crate::platform::session_processes,
            #[cfg(unix)]
            session_of: crate::platform::process_session,
            start: crate::platform::process_start,
            listed_at: crate::platform::start_token_now,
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

    /// Whether a listed process is still the one listed: the same start
    /// token, and on unix the same session. A process either check cannot
    /// confirm is left alone.
    fn still_listed(&self, process: crate::platform::ProgramIdentity, probe: SessionProbe) -> bool {
        crate::platform::ProgramIdentity::liveness(Some(process), probe.start)
            == crate::platform::ProgramLiveness::Runs
            && self.in_session(process.pid, probe)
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
/// left out or recorded with a token the new process does not have. Where
/// there is no session to check (Windows), a member whose token is not
/// earlier than the moment the listing began is a process that took a listed
/// pid since, and is left out.
fn list_session(child_pid: u32, exited: bool, probe: SessionProbe) -> ListedSession {
    let listed_at = (probe.listed_at)();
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
        .filter(|process| listed_at.is_none_or(|at| process.started < at))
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
        crate::platform::signal_listed_process,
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

/// The stages of `signal_session`. Each listed process is checked again
/// (`still_listed`) right before its own signal, not once for the stage, so a
/// pid freed and reused before or between stages, or while the processes
/// before it are signalled, is left alone. `signal` checks the start token
/// once more where the platform can bind the check to the signal
/// (`crate::platform::signal_listed_process`).
fn sweep_listed(
    listed: &ListedSession,
    probe: SessionProbe,
    mut signal: impl FnMut(crate::platform::ProgramIdentity, crate::platform::Signal),
    mut all_gone: impl FnMut(&[u32], std::time::Duration) -> bool,
) -> SweepEnd {
    let grace = std::time::Duration::from_millis(250);
    let mut alive = Vec::new();
    for stage in [
        crate::platform::Signal::Hangup,
        crate::platform::Signal::Terminate,
        crate::platform::Signal::Kill,
    ] {
        let mut signalled = Vec::new();
        for process in &listed.processes {
            if listed.still_listed(*process, probe) {
                signal(*process, stage);
                signalled.push(process.pid);
            }
        }
        if signalled.is_empty() {
            return SweepEnd::NoneLeft;
        }
        if all_gone(&signalled, grace) {
            return SweepEnd::Gone(stage);
        }
        alive = signalled;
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

    // Fork issue 409: a sweep signals only the processes it listed, checked
    // against the session and start token recorded at the listing.
    #[cfg(unix)]
    mod listed_session {
        use super::super::*;
        use crate::platform::{ProcessStart, Signal};
        use std::cell::Cell;

        fn exists(_: u32) -> bool {
            true
        }

        // Unix tells a reused pid by its session; no listing moment is read.
        fn no_listing_moment() -> Option<u64> {
            None
        }

        // The pane's session 500 as listed, before core's kill: the leader
        // 500 and the jobs 501, 502 and 503, started at 1, 2, 3 and 4.
        fn listed_members(_: u32) -> Vec<u32> {
            vec![500, 501, 502, 503]
        }
        fn listed_session_of(pid: u32) -> Option<u32> {
            (500..=503).contains(&pid).then_some(500)
        }
        fn listed_start(pid: u32) -> ProcessStart {
            ProcessStart::table((500..=503).contains(&pid).then(|| u64::from(pid - 499)))
        }
        fn at_listing() -> SessionProbe {
            SessionProbe {
                exists,
                members: listed_members,
                session_of: listed_session_of,
                start: listed_start,
                listed_at: no_listing_moment,
            }
        }

        // After core's kill: the leader is gone, so its session can no
        // longer be read through it. 501 still runs in session 500. 502's
        // pid went to a process in session 900 that has the same token, so
        // only the session tells it apart; 503's went to a process in
        // session 500 started later, so only the token does.
        fn killed_session_of(pid: u32) -> Option<u32> {
            match pid {
                501 | 503 => Some(500),
                502 => Some(900),
                _ => None,
            }
        }
        fn killed_start(pid: u32) -> ProcessStart {
            ProcessStart::table(match pid {
                501 => Some(2),
                502 => Some(3),
                503 => Some(40),
                _ => None,
            })
        }
        fn leader_gone() -> SessionProbe {
            SessionProbe {
                exists,
                members: |_| Vec::new(),
                session_of: killed_session_of,
                start: killed_start,
                listed_at: no_listing_moment,
            }
        }

        // The same reuses, with the leader still running (a kill that did
        // not take, or a PTY pane's close).
        fn live_session_of(pid: u32) -> Option<u32> {
            if pid == 500 {
                Some(500)
            } else {
                killed_session_of(pid)
            }
        }
        fn live_start(pid: u32) -> ProcessStart {
            if pid == 500 {
                ProcessStart::Started(1)
            } else {
                killed_start(pid)
            }
        }
        fn leader_runs() -> SessionProbe {
            SessionProbe {
                exists,
                members: listed_members,
                session_of: live_session_of,
                start: live_start,
                listed_at: no_listing_moment,
            }
        }

        // The session as listed, except for the pid a later process took
        // while the sweep ran: it is in session 500 too, started at 40.
        thread_local! {
            static TAKEN: Cell<Option<u32>> = const { Cell::new(None) };
        }
        fn mid_sweep_start(pid: u32) -> ProcessStart {
            if TAKEN.get() == Some(pid) {
                ProcessStart::Started(40)
            } else {
                listed_start(pid)
            }
        }
        fn mid_sweep() -> SessionProbe {
            SessionProbe {
                start: mid_sweep_start,
                ..at_listing()
            }
        }

        /// Sweeps `listed` with `probe`, every target outliving every stage;
        /// returns how it ended and each signal sent, in order.
        fn sweep(listed: &ListedSession, probe: SessionProbe) -> (SweepEnd, Vec<(u32, Signal)>) {
            let mut sent = Vec::new();
            let end = sweep_listed(
                listed,
                probe,
                |process, signal| sent.push((process.pid, signal)),
                |_, _| false,
            );
            (end, sent)
        }

        fn signalled(sent: &[(u32, Signal)]) -> Vec<u32> {
            let mut pids: Vec<u32> = sent.iter().map(|(pid, _)| *pid).collect();
            pids.sort_unstable();
            pids.dedup();
            pids
        }

        #[test]
        fn a_listed_pid_whose_start_token_changed_is_not_signalled() {
            let listed = list_session(500, false, at_listing());
            assert!(listed
                .processes
                .iter()
                .any(|p| p.pid == 503 && p.started == 4));
            let (_, sent) = sweep(&listed, leader_gone());
            assert!(!signalled(&sent).contains(&503), "{sent:?}");
        }

        #[test]
        fn a_listed_pid_now_in_another_session_is_not_signalled() {
            let listed = list_session(500, false, at_listing());
            assert!(listed.processes.iter().any(|p| p.pid == 502));
            let (_, sent) = sweep(&listed, leader_gone());
            assert!(!signalled(&sent).contains(&502), "{sent:?}");
        }

        #[test]
        fn a_listed_pid_still_in_its_session_with_its_token_is_signalled_at_every_stage() {
            let listed = list_session(500, false, at_listing());
            let (end, sent) = sweep(&listed, leader_gone());
            assert_eq!(
                sent,
                vec![
                    (501, Signal::Hangup),
                    (501, Signal::Terminate),
                    (501, Signal::Kill),
                ]
            );
            assert_eq!(end, SweepEnd::Alive(vec![501]));

            let end = sweep_listed(&listed, leader_gone(), |_, _| {}, |_, _| true);
            assert_eq!(
                end,
                SweepEnd::Gone(Signal::Hangup),
                "it stops once all are gone"
            );
        }

        #[test]
        fn a_gone_leader_still_leaves_reused_pids_alone() {
            let listed = list_session(500, false, at_listing());
            // What the old recheck read: the leader's session, now unreadable.
            assert_eq!((leader_gone().session_of)(500), None);
            let (_, gone) = sweep(&listed, leader_gone());
            assert_eq!(signalled(&gone), vec![501]);

            let (_, runs) = sweep(&listed, leader_runs());
            assert_eq!(
                signalled(&runs),
                vec![500, 501],
                "a running leader is signalled with its jobs, the reused pids are not"
            );
        }

        #[test]
        fn a_session_that_could_not_be_listed_signals_nothing() {
            let unreadable = SessionProbe {
                session_of: |_| None,
                ..at_listing()
            };
            let listed = list_session(500, false, unreadable);
            assert!(listed.is_empty(), "no blind sweep: {listed:?}");
            let (end, sent) = sweep(&listed, leader_runs());
            assert_eq!(end, SweepEnd::NoneLeft);
            assert!(sent.is_empty(), "{sent:?}");
        }

        #[test]
        fn a_listing_leaves_out_what_it_cannot_identify() {
            // 600's token cannot be read; 601 is in another session by the
            // time its token is read.
            let probe = SessionProbe {
                members: |_| vec![500, 501, 600, 601],
                session_of: |pid| match pid {
                    500 | 501 | 600 => Some(500),
                    601 => Some(900),
                    _ => None,
                },
                start: |pid| match pid {
                    500 => ProcessStart::Started(1),
                    501 => ProcessStart::Started(2),
                    601 => ProcessStart::Started(7),
                    _ => ProcessStart::Unknown,
                },
                ..at_listing()
            };
            let listed = list_session(500, false, probe);
            let (_, sent) = sweep(&listed, probe);
            assert_eq!(signalled(&sent), vec![500, 501]);
        }

        #[test]
        fn a_pid_reused_during_a_wait_gets_no_later_signal() {
            TAKEN.set(None);
            let listed = list_session(500, false, at_listing());
            let mut sent = Vec::new();
            let mut waits = 0;
            let end = sweep_listed(
                &listed,
                mid_sweep(),
                |process, signal| sent.push((process.pid, signal)),
                |_, _| {
                    // 501 ends after its hangup and a later process takes its pid.
                    waits += 1;
                    if waits == 1 {
                        TAKEN.set(Some(501));
                    }
                    false
                },
            );
            let to_501: Vec<(u32, Signal)> = sent
                .iter()
                .copied()
                .filter(|(pid, _)| *pid == 501)
                .collect();
            assert_eq!(to_501, vec![(501, Signal::Hangup)], "{sent:?}");
            assert_eq!(end, SweepEnd::Alive(vec![500, 502, 503]));
        }

        #[test]
        fn a_pid_reused_while_an_earlier_one_is_signalled_is_left_alone() {
            TAKEN.set(None);
            let listed = list_session(500, false, at_listing());
            let mut sent = Vec::new();
            sweep_listed(
                &listed,
                mid_sweep(),
                |process, signal| {
                    sent.push((process.pid, signal));
                    // 502 ends while 501 is signalled and a later process
                    // takes its pid before the stage reaches it.
                    if process.pid == 501 {
                        TAKEN.set(Some(502));
                    }
                },
                |_, _| false,
            );
            assert!(!signalled(&sent).contains(&502), "{sent:?}");
            assert_eq!(signalled(&sent), vec![500, 501, 503]);
        }

        #[test]
        fn a_recheck_that_cannot_confirm_a_pid_leaves_it_alone() {
            let listed = list_session(500, false, at_listing());
            // 501's token and 502's session can no longer be read.
            let unsure = SessionProbe {
                session_of: |pid| {
                    if pid == 502 {
                        None
                    } else {
                        listed_session_of(pid)
                    }
                },
                start: |pid| {
                    if pid == 501 {
                        ProcessStart::Unknown
                    } else {
                        listed_start(pid)
                    }
                },
                ..at_listing()
            };
            let (_, sent) = sweep(&listed, unsure);
            assert_eq!(signalled(&sent), vec![500, 503], "{sent:?}");
        }

        #[test]
        fn a_process_started_after_the_listing_began_is_not_listed() {
            // Where there is no session to check (Windows), the listing
            // moment is the check: 503's pid went to a process that started
            // at 40, after the listing began at 10.
            let probe = SessionProbe {
                start: |pid| {
                    if pid == 503 {
                        ProcessStart::Started(40)
                    } else {
                        listed_start(pid)
                    }
                },
                listed_at: || Some(10),
                ..at_listing()
            };
            let listed = list_session(500, false, probe);
            let pids: Vec<u32> = listed.processes.iter().map(|p| p.pid).collect();
            assert_eq!(pids, vec![500, 501, 502]);
        }
    }
}
