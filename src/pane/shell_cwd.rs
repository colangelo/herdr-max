//! The directory of the shell or agent a pane's user is in front of.
//!
//! To find it, the children of the pane's own program and every process of the
//! job in front are read, with their command lines. A pane at rest gives the
//! same answer each time, so [`ShellCwdWatch`] remembers which process gave it
//! and asks only that one, as long as the same job is in front.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::usable_process_cwd;
use crate::platform::ForegroundJob;

/// How often a pane looks at its working directory.
///
/// Deliberately its own cadence rather than the agent probe's: `cd` is a shell
/// builtin, so it changes no process group and would never trigger a probe. A
/// pane that is `cd`-ed and then left alone still has to report where it is.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// How long after a change every look is a full walk: a program that has just
/// started may still start the shell or agent that counts.
const SETTLE: Duration = Duration::from_secs(5);

/// How often a pane at rest does the full walk all the same. A program that is
/// replaced inside its own process group shows in nothing cheaper.
const WALK_EVERY: Duration = Duration::from_secs(10);

/// The process that answers for a pane, and where it was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Source {
    /// The pane's own program.
    child: u32,
    /// The process whose terminal the job in front has: `child`, or the one
    /// that owns the PTY below a wrapper.
    terminal_of: u32,
    /// The job in front there.
    group: Option<u32>,
    /// Its directory is the pane's.
    program: u32,
}

/// What a walk found. `source` is empty when a stand-in answered, or nobody:
/// then the next look walks again.
#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    cwd: Option<PathBuf>,
    source: Option<Source>,
}

/// The questions to the system, so the order and the count of them can be
/// tested without a process tree.
trait Processes {
    /// The PTY below a wrapper: its owner and the job in front of it.
    fn nested_job(&mut self, child: u32) -> Option<(u32, ForegroundJob)>;
    fn foreground_group(&mut self, pid: u32) -> Option<u32>;
    fn cwd(&mut self, pid: u32) -> Option<PathBuf>;
}

struct System;

impl Processes for System {
    /// Nothing where no wrapper can present a nested PTY, so there the walk is
    /// the direct child's directory and needs no platform branch.
    fn nested_job(&mut self, child: u32) -> Option<(u32, ForegroundJob)> {
        crate::render_prof::event("pane.cwd_walk");
        crate::platform::nested_foreground_job_with_owner(child)
    }

    fn foreground_group(&mut self, pid: u32) -> Option<u32> {
        crate::detect::foreground_process_group_id(pid)
    }

    fn cwd(&mut self, pid: u32) -> Option<PathBuf> {
        usable_process_cwd(pid)
    }
}

/// The full walk.
///
/// The pane's own child answers only when it *is* the shell in front. A wrapper
/// (`atuin`, a container shim, an agent runner) runs the shell again inside a
/// PTY of its own and then never leaves the directory it was launched in, so the
/// nested job is consulted first and the direct child is the fallback.
fn walk(child: u32, system: &mut impl Processes) -> Found {
    if child == 0 {
        return Found::default();
    }
    let Some((owner, job)) = system.nested_job(child) else {
        let cwd = system.cwd(child);
        let source = cwd.is_some().then(|| Source {
            child,
            terminal_of: child,
            group: system.foreground_group(child),
            program: child,
        });
        return Found { cwd, source };
    };
    let source = |program| Source {
        child,
        terminal_of: owner,
        group: Some(job.process_group_id),
        program,
    };
    // An agent below the wrapper is the process the user sits in front of. Its
    // MCP servers, language servers and runtimes share its job and may sit in
    // other directories, so no member may stand in for it, and neither may the
    // wrapper's launch directory: when the agent cannot answer (its directory
    // was removed, say) the pane keeps the last directory it knew.
    if let Some((_, _, agent)) = crate::detect::identify_agent_process_in_job(&job) {
        let cwd = system.cwd(agent);
        let source = cwd.is_some().then(|| source(agent));
        return Found { cwd, source };
    }
    // The leader is the process the user is actually sitting in front of, so a
    // member that merely inherited a different directory must not win.
    let leader = job.process_group_id;
    if job.processes.iter().any(|process| process.pid == leader) {
        if let Some(cwd) = system.cwd(leader) {
            return Found {
                cwd: Some(cwd),
                source: Some(source(leader)),
            };
        }
    }
    let members = job.processes.iter().map(|process| process.pid);
    let cwd = members
        .filter(|pid| *pid != leader)
        .chain([child])
        .find_map(|pid| system.cwd(pid));
    Found { cwd, source: None }
}

/// The pane's directory from a full walk made now, for what is about to open in
/// it. The process walk is never held across the lock, and a walk that finds
/// nothing leaves the last known directory in place.
pub(super) fn refresh(child: u32, known: &Mutex<Option<PathBuf>>) {
    publish(walk(child, &mut System).cwd, known);
}

fn publish(cwd: Option<PathBuf>, known: &Mutex<Option<PathBuf>>) {
    let Some(cwd) = cwd else {
        return;
    };
    if let Ok(mut known) = known.lock() {
        if known.as_ref() != Some(&cwd) {
            *known = Some(cwd);
        }
    }
}

/// Keeps a pane's `known` directory up to date, so a redraw only reads it.
pub(super) struct ShellCwdWatch {
    known: Arc<Mutex<Option<PathBuf>>>,
    /// Where in [`WALK_EVERY`] this pane does its walks: panes that start
    /// together, as after an update, must not all walk in the same second.
    turn: Duration,
    looked_at: Option<Instant>,
    source: Option<Source>,
    changed_at: Option<Instant>,
    next_walk: Option<Instant>,
}

impl ShellCwdWatch {
    pub(super) fn new(pane: crate::layout::PaneId, known: Arc<Mutex<Option<PathBuf>>>) -> Self {
        Self {
            known,
            turn: turn(pane.raw()),
            looked_at: None,
            source: None,
            changed_at: None,
            next_walk: None,
        }
    }

    pub(super) fn look(&mut self, child: u32, now: Instant) {
        self.look_with(child, now, &mut System);
    }

    fn look_with(&mut self, child: u32, now: Instant, system: &mut impl Processes) {
        if self
            .looked_at
            .is_some_and(|last| now.saturating_duration_since(last) < LOOK_EVERY)
        {
            return;
        }
        self.looked_at = Some(now);
        let cwd = self
            .ask_the_source(child, now, system)
            .or_else(|| self.walk(child, now, system));
        publish(cwd, &self.known);
    }

    /// The short way: nothing when the full walk is due or the job in front is
    /// another one.
    fn ask_the_source(
        &self,
        child: u32,
        now: Instant,
        system: &mut impl Processes,
    ) -> Option<PathBuf> {
        let source = self.source.filter(|source| source.child == child)?;
        if self.next_walk.is_none_or(|due| now >= due)
            || system.foreground_group(source.terminal_of) != source.group
        {
            return None;
        }
        system.cwd(source.program)
    }

    fn walk(&mut self, child: u32, now: Instant, system: &mut impl Processes) -> Option<PathBuf> {
        let found = walk(child, system);
        if found.source.is_none() || found.source != self.source {
            self.source = found.source;
            self.changed_at = Some(now);
            self.next_walk = None;
        } else if let Some(due) = self.next_walk.as_mut() {
            // In step with its own turn, also after a look that came late.
            while *due <= now {
                *due += WALK_EVERY;
            }
        } else if self
            .changed_at
            .is_none_or(|changed| now.saturating_duration_since(changed) >= SETTLE)
        {
            self.next_walk = Some(now + self.turn);
        }
        found.cwd
    }
}

/// Spreads any run of neighbouring numbers evenly over [`WALK_EVERY`].
fn turn(pane: u32) -> Duration {
    let share = pane.wrapping_mul(0x9E37_79B9);
    WALK_EVERY.mul_f64(f64::from(share) / f64::from(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::ForegroundProcess;

    const SHELL: u32 = 7;
    const WRAPPED: u32 = 20;

    /// A pane's processes, and the count of the questions about them.
    #[derive(Default)]
    struct Pane {
        /// The PTY below the wrapper: its owner and the job in front.
        nested: Option<(u32, ForegroundJob)>,
        group: Option<u32>,
        gone: Vec<u32>,
        /// Where a process is, when it is not in `/p<pid>`.
        moved: Vec<(u32, &'static str)>,
        walks: usize,
    }

    impl Processes for Pane {
        fn nested_job(&mut self, _child: u32) -> Option<(u32, ForegroundJob)> {
            self.walks += 1;
            self.nested.clone()
        }

        fn foreground_group(&mut self, pid: u32) -> Option<u32> {
            match &self.nested {
                Some((owner, job)) if *owner == pid => Some(job.process_group_id),
                _ => self.group,
            }
        }

        fn cwd(&mut self, pid: u32) -> Option<PathBuf> {
            let moved = self.moved.iter().find(|(moved, _)| *moved == pid);
            (!self.gone.contains(&pid)).then(|| match moved {
                Some((_, cwd)) => PathBuf::from(cwd),
                None => PathBuf::from(format!("/p{pid}")),
            })
        }
    }

    fn process(pid: u32, name: &str) -> ForegroundProcess {
        ForegroundProcess {
            pid,
            name: name.to_string(),
            argv0: None,
            argv: None,
            cmdline: None,
        }
    }

    fn job(group: u32, pids: &[u32]) -> ForegroundJob {
        ForegroundJob {
            process_group_id: group,
            processes: pids.iter().map(|pid| process(*pid, "sh")).collect(),
        }
    }

    fn wrapped() -> Pane {
        Pane {
            nested: Some((WRAPPED, job(WRAPPED, &[WRAPPED]))),
            group: Some(SHELL),
            ..Pane::default()
        }
    }

    // Fork issue 304: behind atuin the pane reported the directory of a language
    // server claude had started, and the space lost its branch line.
    fn wrapped_claude() -> Pane {
        let job = ForegroundJob {
            process_group_id: 1905,
            processes: vec![
                process(2460, "python3.13"),
                process(2124, "node"),
                process(2301, "pyright-langserver"),
                ForegroundProcess {
                    argv0: Some("claude".into()),
                    ..process(1905, "2.1.330")
                },
            ],
        };
        Pane {
            nested: Some((WRAPPED, job)),
            ..Pane::default()
        }
    }

    fn found(pane: &mut Pane) -> Option<String> {
        walk(SHELL, pane).cwd.map(|cwd| cwd.display().to_string())
    }

    #[test]
    fn the_direct_child_answers_without_a_nested_pty() {
        assert_eq!(found(&mut Pane::default()).as_deref(), Some("/p7"));
    }

    #[test]
    fn a_wrapper_s_own_directory_does_not_outrank_the_shell_it_re_runs() {
        assert_eq!(found(&mut wrapped()).as_deref(), Some("/p20"));
    }

    #[test]
    fn the_leader_of_the_nested_job_goes_before_an_earlier_member() {
        let mut pane = wrapped();
        pane.nested = Some((WRAPPED, job(20, &[10, 20])));
        assert_eq!(found(&mut pane).as_deref(), Some("/p20"));
        pane.gone = vec![20];
        assert_eq!(found(&mut pane).as_deref(), Some("/p10"));
        pane.gone = vec![10, 20];
        assert_eq!(found(&mut pane).as_deref(), Some("/p7"), "the child");
        pane.gone = vec![10, 20, SHELL];
        assert_eq!(found(&mut pane), None);
    }

    #[test]
    fn a_pane_with_no_child_is_not_looked_at() {
        let mut pane = Pane::default();
        assert_eq!(walk(0, &mut pane), Found::default());
        assert_eq!(pane.walks, 0);
    }

    #[test]
    fn a_wrapped_agent_answers_for_itself_and_no_helper_does() {
        let mut pane = wrapped_claude();
        assert_eq!(found(&mut pane).as_deref(), Some("/p1905"));
        pane.gone = vec![1905];
        assert_eq!(
            found(&mut pane),
            None,
            "a helper's or the wrapper's directory must not stand in for the agent's"
        );
    }

    /// A watch on its own clock.
    struct Watched {
        watch: ShellCwdWatch,
        start: Instant,
        at: Duration,
    }

    impl Watched {
        fn new(pane: u32) -> Self {
            Self {
                watch: ShellCwdWatch::new(
                    crate::layout::PaneId::from_raw(pane),
                    Arc::new(Mutex::new(None)),
                ),
                start: Instant::now(),
                at: Duration::ZERO,
            }
        }

        /// One look, a second after the last; whether it was a full walk.
        fn second(&mut self, pane: &mut Pane) -> bool {
            self.at += LOOK_EVERY;
            let before = pane.walks;
            self.watch.look_with(SHELL, self.start + self.at, pane);
            pane.walks > before
        }

        fn rest(&mut self, pane: &mut Pane, seconds: usize) -> usize {
            (0..seconds).filter(|_| self.second(pane)).count()
        }

        fn known(&self) -> Option<String> {
            let known = self.watch.known.lock().unwrap();
            known.as_ref().map(|cwd| cwd.display().to_string())
        }
    }

    // #671: every pane walked its process tree once a second, for good.
    #[test]
    fn a_pane_at_rest_walks_six_times_a_minute() {
        for mut pane in [Pane::default(), wrapped(), wrapped_claude()] {
            let mut watched = Watched::new(1);
            watched.rest(&mut pane, 20);
            assert_eq!(watched.rest(&mut pane, 60), 6);
        }
    }

    #[test]
    fn a_cd_shows_at_the_next_look() {
        for (mut pane, program) in [(Pane::default(), SHELL), (wrapped(), WRAPPED)] {
            let mut watched = Watched::new(1);
            watched.rest(&mut pane, 20);
            for cwd in ["/one", "/two", "/three"] {
                pane.moved = vec![(program, cwd)];
                watched.second(&mut pane);
                assert_eq!(watched.known().as_deref(), Some(cwd));
            }
        }
    }

    #[test]
    fn another_job_in_front_is_walked_at_once_and_for_a_while() {
        let mut pane = wrapped();
        let mut watched = Watched::new(1);
        watched.rest(&mut pane, 20);

        pane.nested = Some((WRAPPED, job(30, &[30])));
        assert!(watched.second(&mut pane));
        assert_eq!(watched.known().as_deref(), Some("/p30"));
        // It may still start the agent that counts, inside its own group. The
        // pane's own turn for a walk comes later than this.
        watched.rest(&mut pane, 4);
        pane.nested = Some((WRAPPED, wrapped_claude_in(30)));
        watched.second(&mut pane);
        assert_eq!(watched.known().as_deref(), Some("/p31"));
    }

    /// The same job, where claude has started below the leader.
    fn wrapped_claude_in(group: u32) -> ForegroundJob {
        let mut job = job(group, &[group]);
        job.processes.push(process(group + 1, "claude"));
        job
    }

    #[test]
    fn a_program_replaced_inside_its_group_shows_within_ten_seconds() {
        let mut pane = wrapped();
        let mut watched = Watched::new(1);
        watched.rest(&mut pane, 20);
        pane.nested = Some((WRAPPED, wrapped_claude_in(WRAPPED)));
        watched.rest(&mut pane, 10);
        assert_eq!(watched.known().as_deref(), Some("/p21"));
    }

    #[test]
    fn a_program_that_cannot_answer_is_looked_for_again() {
        let mut pane = wrapped_claude();
        let mut watched = Watched::new(1);
        watched.rest(&mut pane, 20);
        pane.gone = vec![1905];
        assert_eq!(watched.rest(&mut pane, 5), 5);
        assert_eq!(watched.known().as_deref(), Some("/p1905"), "the last known");

        // A stand-in answers only until the leader can.
        let mut pane = wrapped();
        pane.gone = vec![WRAPPED];
        watched = Watched::new(1);
        assert_eq!(watched.rest(&mut pane, 20), 20);
        assert_eq!(watched.known().as_deref(), Some("/p7"));
        pane.gone.clear();
        watched.second(&mut pane);
        assert_eq!(watched.known().as_deref(), Some("/p20"));
    }

    #[test]
    fn two_looks_in_one_second_ask_once() {
        let mut pane = Pane::default();
        let mut watched = Watched::new(1);
        watched.second(&mut pane);
        pane.moved = vec![(SHELL, "/soon")];
        let soon = watched.start + watched.at + LOOK_EVERY / 2;
        watched.watch.look_with(SHELL, soon, &mut pane);
        assert_eq!(watched.known().as_deref(), Some("/p7"));
    }

    // After an update all panes start in the same moment.
    #[test]
    fn panes_that_start_together_walk_in_turns() {
        let mut panes: Vec<_> = (100..185)
            .map(|id| (Watched::new(id), Pane::default()))
            .collect();
        for (watched, pane) in &mut panes {
            watched.rest(pane, 30);
        }
        let walks: Vec<usize> = (0..10)
            .map(|_| {
                let walked = panes.iter_mut().map(|(watched, pane)| watched.second(pane));
                walked.filter(|walked| *walked).count()
            })
            .collect();
        assert_eq!(walks.iter().sum::<usize>(), 85);
        assert!(
            walks.iter().all(|walks| (5..=12).contains(walks)),
            "{walks:?}"
        );
    }
}
