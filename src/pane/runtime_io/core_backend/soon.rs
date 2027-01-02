//! A start the server's main loop waits for only a moment (fork issue 669).
//!
//! A herdr-core that hangs answers nothing for up to 20 s: the run, a new
//! connection and the search for the lost run wait 5 s each. A new pane does
//! not hold the loop for that long: its program starts on a thread, and after
//! [`LIMIT`] the caller goes on.
//!
//! - Core was not asked to run the program yet: it never will be, and the
//!   caller may start it on the PTY (`NotStarted`), as after any connect that
//!   fails. The same goes, at once, for each start while an earlier one hangs.
//! - Core was asked: a second copy could run, so the caller gets an error
//!   (`TooSlow`). What still comes up is ended by its launch label, as no pane
//!   shows it.
//!
//! Only a caller that loses nothing asks for it
//! ([`crate::pane::RuntimeChoice::PreferredSoon`]). A restored or suspended
//! pane waits as long as it takes.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tracing::warn;

use super::client::CoreError;
use super::pane_io::{Connector, CoreSpawn, StartFailure, StartedCore};
use crate::view::instance::LAUNCH_LABEL;

/// A healthy start takes about 15 ms, and 0.12 s on a busy Mac.
const LIMIT: Duration = Duration::from_secs(3);

/// How long a program is looked for that core may still start, and for how long
/// once core answers again.
const LOOK_FOR: Duration = Duration::from_secs(600);
const LOOK_AFTER_ANSWER: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });
const LOOK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 5_000 });

/// The starts nobody waits for any more that still run.
static LATE: AtomicUsize = AtomicUsize::new(0);

type Outcome = (Result<StartedCore, StartFailure>, u32);

#[derive(Default)]
struct Slot {
    outcome: Option<Outcome>,
    /// The thread is through, with an outcome or not.
    over: bool,
    /// The thread has a connection and asks core to run the program.
    asked: bool,
    given_up: bool,
}

#[derive(Default)]
struct Start {
    slot: Mutex<Slot>,
    changed: Condvar,
}

impl Start {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `connector`, which gives nothing once the caller gave up. Under one
    /// lock: either core is asked and the caller knows, or it never is.
    fn gate(self: &Arc<Self>, connector: Connector) -> Connector {
        let start = Arc::clone(self);
        Arc::new(move || {
            let client = connector()?;
            let mut slot = start.slot();
            if slot.given_up && !slot.asked {
                return Err(CoreError::Unavailable("its pane was given up".into()));
            }
            slot.asked = true;
            Ok(client)
        })
    }
}

/// The thread's side of a start: says that it is over, also when it unwinds.
struct Finish {
    start: Arc<Start>,
    over: bool,
}

impl Finish {
    /// Gives the outcome to the caller, or back when nobody waits for it.
    fn hand_over(&mut self, outcome: Option<Outcome>) -> Option<Outcome> {
        self.over = true;
        let mut slot = self.start.slot();
        slot.over = true;
        if slot.given_up {
            LATE.fetch_sub(1, Ordering::AcqRel);
            return outcome;
        }
        slot.outcome = outcome;
        self.start.changed.notify_all();
        None
    }
}

impl Drop for Finish {
    fn drop(&mut self) {
        if !self.over {
            self.hand_over(None);
        }
    }
}

/// Ends what core still runs for `launch`, whose pane was given up. A core that
/// hung does what it was asked once it goes on, so this looks for a while.
fn end_late_program(connector: &Connector, launch: &str) {
    let asked_at = Instant::now();
    let mut answered_at: Option<Instant> = None;
    while asked_at.elapsed() < LOOK_FOR
        && answered_at.is_none_or(|first| first.elapsed() < LOOK_AFTER_ANSWER)
    {
        match StartedCore::end_launched(connector, launch) {
            Ok(true) => {
                warn!(
                    launch,
                    "herdr-core started a program after its pane was given up; ended it"
                );
                return;
            }
            Ok(false) => {
                answered_at.get_or_insert_with(Instant::now);
            }
            Err(_) => {}
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

fn no_answer(what: &str) -> CoreError {
    CoreError::Unavailable(what.into())
}

/// [`StartedCore::start`], for at most [`LIMIT`], and for no time at all while
/// an earlier start still hangs.
pub(crate) fn start(
    spawn: CoreSpawn,
    child_pid: &AtomicU32,
    connector: Connector,
) -> Result<StartedCore, StartFailure> {
    start_within(LIMIT, spawn, child_pid, connector)
}

fn start_within(
    limit: Duration,
    mut spawn: CoreSpawn,
    child_pid: &AtomicU32,
    connector: Connector,
) -> Result<StartedCore, StartFailure> {
    let (pane, asked_at) = (spawn.pane_id.raw(), Instant::now());
    if LATE.load(Ordering::Acquire) > 0 {
        warn!(
            pane,
            waited_ms = 0,
            "herdr-core still hangs on an earlier start; the pane opens without it"
        );
        return Err(StartFailure::NotStarted(no_answer(
            "an earlier start still hangs",
        )));
    }
    let launch = crate::platform::random_token().map_err(|err| {
        StartFailure::NotStarted(CoreError::Unavailable(format!("no launch id: {err}")))
    })?;
    spawn.labels.insert(
        LAUNCH_LABEL.into(),
        serde_json::Value::String(launch.clone()),
    );
    let start = Arc::new(Start::default());
    let finish = Finish {
        start: Arc::clone(&start),
        over: false,
    };
    let runtime = tokio::runtime::Handle::try_current().ok();
    let thread = crate::thread_spawn::spawn_named_with(
        "herdr-core-start",
        (spawn, connector, finish),
        move |(spawn, connector, mut finish)| {
            let _runtime = runtime.as_ref().map(tokio::runtime::Handle::enter);
            let pid = AtomicU32::new(0);
            let gate = finish.start.gate(Arc::clone(&connector));
            let started = StartedCore::start(spawn, &pid, gate);
            match finish.hand_over(Some((started, pid.into_inner()))) {
                // It may run now, or once core goes on.
                Some((Ok(_) | Err(StartFailure::Unknown(_)), _)) => {
                    end_late_program(&connector, &launch);
                }
                Some((Err(err), _)) => warn!(?err, "a late start in herdr-core failed"),
                None => {}
            }
        },
    );
    if let Err(((spawn, connector, _finish), err)) = thread {
        warn!(%err, "no thread for a start in herdr-core; the main loop waits for it");
        return StartedCore::start(spawn, child_pid, connector);
    }
    let deadline = asked_at + limit;
    let mut slot = start.slot();
    while !slot.over {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            slot.given_up = true;
            LATE.fetch_add(1, Ordering::AcqRel);
            let err = no_answer("no answer in time");
            let waited_ms = asked_at.elapsed().as_millis();
            if slot.asked {
                warn!(
                    pane,
                    waited_ms, "herdr-core took the start and gave no answer; the pane is given up"
                );
            } else {
                warn!(
                    pane,
                    waited_ms, "no connection to herdr-core in time; the pane opens without it"
                );
            }
            return Err(if slot.asked {
                StartFailure::TooSlow(err)
            } else {
                StartFailure::NotStarted(err)
            });
        }
        slot = start
            .changed
            .wait_timeout(slot, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    let (started, pid) = slot
        .outcome
        .take()
        .ok_or_else(|| StartFailure::Unknown(no_answer("the start broke off")))?;
    // Before the parser starts, as `StartedCore::start` does it.
    child_pid.store(pid, Ordering::Release);
    started
}

#[cfg(test)]
mod tests {
    use super::super::fake::{FakeCore, FAKE_CORE_PID};
    use super::super::{client, core_spawn_from};
    use super::*;

    const SHORT: Duration = Duration::from_millis(150);

    fn spawn() -> CoreSpawn {
        let mut command = portable_pty::CommandBuilder::new("/bin/sh");
        command.cwd("/tmp");
        core_spawn_from(crate::layout::PaneId::alloc(), &command, 24, 80).expect("spawn")
    }

    fn connector(core: &FakeCore) -> Connector {
        let socket = core.socket.clone();
        Arc::new(move || client::connect_at(&socket).map(|(client, _)| client))
    }

    fn kills(core: &FakeCore) -> usize {
        let methods = core.methods();
        methods.iter().filter(|it| *it == "terminal.kill").count()
    }

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_start_in_time_is_the_start_of_before() {
        let core = FakeCore::start();
        let pid = AtomicU32::new(0);
        let started = start(spawn(), &pid, connector(&core));
        assert!(started.is_ok());
        assert_eq!(pid.into_inner(), FAKE_CORE_PID);
        assert_eq!(kills(&core), 0);
        // What core refuses comes back as it is, for the PTY to take over.
        let core = FakeCore::start_with(|config| config.failing = vec!["terminal.run"]);
        let refused = start(spawn(), &AtomicU32::new(0), connector(&core));
        assert!(matches!(refused, Err(StartFailure::NotStarted(_))));
    }

    #[test]
    fn a_hanging_core_holds_one_caller_for_the_limit_and_the_next_not_at_all() {
        let core = FakeCore::start();
        core.hold_replies(vec!["terminal.run"]);
        let pid = AtomicU32::new(0);
        let first = start_within(SHORT, spawn(), &pid, connector(&core));
        assert!(matches!(first, Err(StartFailure::TooSlow(_))));
        let runs = core.methods().len();
        // The limit would be an hour: it does not even ask core.
        let hour = Duration::from_secs(3600);
        for _ in 0..10 {
            let next = start_within(hour, spawn(), &pid, connector(&core));
            assert!(matches!(next, Err(StartFailure::NotStarted(_))));
        }
        assert_eq!(core.methods().len(), runs);
        assert_eq!(pid.load(Ordering::Acquire), 0);

        // Core goes on: what it started for nobody ends, and the next start works.
        core.release_replies();
        wait_until("the late program is ended", || kills(&core) == 1);
        wait_until("a start works again", || {
            start_within(hour, spawn(), &pid, connector(&core)).is_ok()
        });
        assert_eq!(kills(&core), 1, "only the late one");
    }

    /// The address of the late start can hold another program by then.
    #[test]
    fn a_late_start_ends_nothing_with_another_launch_label() {
        let core = FakeCore::start();
        core.hold_replies(vec!["terminal.attach"]);
        let late = start_within(SHORT, spawn(), &AtomicU32::new(0), connector(&core));
        assert!(matches!(late, Err(StartFailure::TooSlow(_))));
        let mut other = core.terminal("t1").expect("the late program");
        other["labels"][LAUNCH_LABEL] = "another".into();
        core.add_terminal(other);
        core.release_replies();
        wait_until("the late start is over", || {
            LATE.load(Ordering::Acquire) == 0
        });
        wait_until("it looked for the label", || {
            core.methods()
                .iter()
                .any(|method| method == "terminal.list")
        });
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(kills(&core), 0);
        assert_eq!(core.terminal("t1").expect("t1")["state"], "live");
    }

    /// Core lost the answer, or does what it was asked only later.
    #[test]
    fn a_program_that_core_may_still_run_is_looked_for_and_ended() {
        let core = FakeCore::start_with(|config| config.lose_run_reply = true);
        let connect = connector(&core);
        let calls = AtomicUsize::new(0);
        let once_away: Connector = Arc::new(move || {
            if calls.fetch_add(1, Ordering::AcqRel) == 1 {
                std::thread::sleep(SHORT * 2);
                return Err(CoreError::Unavailable("away".into()));
            }
            connect()
        });
        let late = start_within(SHORT, spawn(), &AtomicU32::new(0), once_away);
        assert!(matches!(late, Err(StartFailure::TooSlow(_))));
        wait_until("the program is ended", || kills(&core) == 1);

        let core = FakeCore::start();
        let connect = connector(&core);
        let look = std::thread::spawn(move || end_late_program(&connect, "late"));
        let program = |address: &str, launch: &str| {
            core.add_terminal(serde_json::json!({"address": address, "pid": FAKE_CORE_PID,
                "state": "live", "labels": {LAUNCH_LABEL: launch}}));
        };
        program("t8", "another");
        wait_until("it looks", || core.methods().len() > 2);
        program("t9", "late");
        look.join().expect("it ends by itself");
        assert_eq!(core.terminal("t8").expect("t8")["state"], "live");
        assert_eq!(core.terminal("t9").expect("t9")["state"], "finished");
    }

    /// The PTY runs the program then: core must never do it too.
    #[test]
    fn a_core_that_was_not_asked_in_time_is_never_asked() {
        let core = FakeCore::start();
        let connect = connector(&core);
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let slow: Connector = Arc::new(move || {
            let _ = wait.lock().expect("lock").recv();
            connect()
        });
        let late = start_within(SHORT, spawn(), &AtomicU32::new(0), slow);
        assert!(matches!(late, Err(StartFailure::NotStarted(_))));
        go.send(()).expect("the thread waits");
        wait_until("the late start is over", || {
            LATE.load(Ordering::Acquire) == 0
        });
        let methods = core.methods();
        assert!(
            !methods.iter().any(|it| it == "terminal.run"),
            "{methods:?}"
        );
    }

    #[test]
    fn a_start_that_breaks_off_holds_nobody() {
        let broken: Connector = Arc::new(|| panic!("for the test"));
        let limit = Duration::from_secs(3600);
        let failed = start_within(limit, spawn(), &AtomicU32::new(0), broken);
        assert!(matches!(failed, Err(StartFailure::Unknown(_))));
        assert_eq!(LATE.load(Ordering::Acquire), 0);
    }
}
