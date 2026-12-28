//! When the server starts its primary core again (openspec/changes/archive/2026-11-22-core-phase3,
//! D3, D3a, D3b). Pure: the clock is passed in.

use std::time::{Duration, Instant};

/// How long the socket must stay missing or refusing before a start. A
/// planned `hc server restart` leaves it missing about 0.4 s with 50
/// terminals and never refusing (design.md § Context), so restarts and
/// updates never get a start added.
pub(crate) const DOWN_BEFORE_START: Duration = Duration::from_secs(3);
/// How long the socket must stay missing or refusing before a core that never
/// ran for this server is started for the saved panes that wait for it (fork
/// issue 639): after a restart of the computer the core's own login start goes
/// first.
pub(crate) const DOWN_BEFORE_SAVED_START: Duration = Duration::from_secs(30);
/// Loss events this close together are one burst.
const BURST_WINDOW: Duration = Duration::from_secs(2);
const GIVE_UP_BURSTS: usize = 3;
const GIVE_UP_WINDOW: Duration = Duration::from_secs(10 * 60);

/// How a failed connect found the primary's socket. Anything else (a
/// timeout, a refused hello, an old core) is a core that runs, which herdr
/// never restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SocketDown {
    Missing,
    /// The file is there and refuses: a SIGKILLed core leaves it so.
    Refused,
}

/// Whether a connect may start a core that never ran for this server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstStart {
    /// The server's own connector, for a new pane: at once, as phase 2 did.
    AtOnce,
    /// Saved panes wait for the core: once, after `DOWN_BEFORE_SAVED_START`
    /// (fork issue 639).
    ForSavedPanes,
    /// Any other caller: one that is not running holds nothing to reattach
    /// to (D10).
    Never,
}

/// Why the primary core is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartReason {
    /// Before the server's first connection.
    First,
    /// It ran for this server and went down (D3).
    AfterLoss,
    /// Saved panes waited for it (fork issue 639).
    SavedPanes,
}

/// Whether the primary core may be started now (D3, D3b).
#[derive(Debug, Default)]
pub(crate) struct StartRule {
    ever_connected: bool,
    down_since: Option<Instant>,
    last_start: Option<Instant>,
    /// The one start for saved panes was given.
    saved_panes_start: bool,
    /// Terminals finished with `server_stop`: a person stopped the core,
    /// so herdr does not start it while this stands (D3b).
    stopped_by_person: bool,
}

impl StartRule {
    pub(crate) const fn new() -> Self {
        Self {
            ever_connected: false,
            down_since: None,
            last_start: None,
            saved_panes_start: false,
            stopped_by_person: false,
        }
    }

    pub(crate) fn connected(&mut self) {
        self.ever_connected = true;
        self.down_since = None;
        self.stopped_by_person = false;
    }

    pub(crate) fn stopped_by_person(&mut self) {
        self.stopped_by_person = true;
    }

    #[cfg(test)]
    pub(crate) fn is_stopped_by_person(&self) -> bool {
        self.stopped_by_person
    }

    /// A connect failed with `down` (`None`: the core runs but did not
    /// answer). Why to start the core now, or `None` not to. `first` says
    /// what the caller may start before the first connection; a core that ran
    /// for this server and went down is started for every caller (D10, D3).
    pub(crate) fn should_start(
        &mut self,
        now: Instant,
        down: Option<SocketDown>,
        first: FirstStart,
        gave_up: bool,
    ) -> Option<StartReason> {
        if down.is_none() {
            self.down_since = None;
            return None;
        }
        let since = *self.down_since.get_or_insert(now);
        if self.stopped_by_person || gave_up {
            return None;
        }
        if self
            .last_start
            .is_some_and(|last| now.saturating_duration_since(last) < DOWN_BEFORE_START)
        {
            return None;
        }
        let down_for = now.saturating_duration_since(since);
        let reason = if self.ever_connected {
            (down_for >= DOWN_BEFORE_START).then_some(StartReason::AfterLoss)
        } else {
            match first {
                FirstStart::AtOnce => Some(StartReason::First),
                FirstStart::ForSavedPanes => (!self.saved_panes_start
                    && down_for >= DOWN_BEFORE_SAVED_START)
                    .then_some(StartReason::SavedPanes),
                FirstStart::Never => None,
            }
        }?;
        self.last_start = Some(now);
        self.saved_panes_start |= reason == StartReason::SavedPanes;
        Some(reason)
    }
}

/// Counts loss bursts and gives up on core after the third within ten
/// minutes (D3a). A suspension of core panes and a start of the primary
/// after it went down are loss events. Counting starts alone would never
/// trip on a holder that keeps dying: the core server lives on.
#[derive(Debug, Default)]
pub(crate) struct CoreLossGuard {
    last_event: Option<Instant>,
    bursts: Vec<Instant>,
    gave_up: bool,
}

impl CoreLossGuard {
    pub(crate) const fn new() -> Self {
        Self {
            last_event: None,
            bursts: Vec::new(),
            gave_up: false,
        }
    }

    /// Records a loss event. True when this one made the guard give up.
    pub(crate) fn record(&mut self, now: Instant) -> bool {
        let same_burst = self
            .last_event
            .is_some_and(|last| now.saturating_duration_since(last) <= BURST_WINDOW);
        self.last_event = Some(now);
        if same_burst || self.gave_up {
            return false;
        }
        self.bursts
            .retain(|start| now.saturating_duration_since(*start) < GIVE_UP_WINDOW);
        self.bursts.push(now);
        self.gave_up = self.bursts.len() >= GIVE_UP_BURSTS;
        self.gave_up
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    // V4, V38 (D3): no start before 3 s of a missing or refused socket; a
    // core that runs but does not answer is never started.
    #[test]
    fn a_core_is_started_only_after_three_seconds_down() {
        let start = Instant::now();
        let mut rule = StartRule::default();
        rule.connected();
        for down in [SocketDown::Missing, SocketDown::Refused] {
            let mut rule = StartRule::default();
            rule.connected();
            assert!(rule
                .should_start(start, Some(down), FirstStart::AtOnce, false)
                .is_none());
            assert!(rule
                .should_start(at(start, 2_999), Some(down), FirstStart::AtOnce, false)
                .is_none());
            assert_eq!(
                rule.should_start(at(start, 3_000), Some(down), FirstStart::AtOnce, false),
                Some(StartReason::AfterLoss)
            );
        }
        assert!(rule
            .should_start(start, None, FirstStart::AtOnce, false)
            .is_none());
        assert!(rule
            .should_start(at(start, 10_000), None, FirstStart::AtOnce, false)
            .is_none());

        // A planned restart: missing 0.4 s, then back.
        assert!(rule
            .should_start(start, Some(SocketDown::Missing), FirstStart::AtOnce, false)
            .is_none());
        assert!(rule
            .should_start(
                at(start, 400),
                Some(SocketDown::Missing),
                FirstStart::AtOnce,
                false
            )
            .is_none());
        rule.connected();
        assert!(rule
            .should_start(
                at(start, 3_500),
                Some(SocketDown::Missing),
                FirstStart::AtOnce,
                false
            )
            .is_none());
    }

    #[test]
    fn the_first_connection_may_start_a_core_at_once_and_starts_are_spaced() {
        let start = Instant::now();
        let mut rule = StartRule::default();
        assert!(rule
            .should_start(start, Some(SocketDown::Missing), FirstStart::Never, false)
            .is_none());
        let mut first = StartRule::default();
        assert_eq!(
            first.should_start(start, Some(SocketDown::Missing), FirstStart::AtOnce, false),
            Some(StartReason::First)
        );
        assert!(first
            .should_start(
                at(start, 1_000),
                Some(SocketDown::Missing),
                FirstStart::AtOnce,
                false
            )
            .is_none());
        assert!(first
            .should_start(
                at(start, 3_000),
                Some(SocketDown::Missing),
                FirstStart::AtOnce,
                false
            )
            .is_some());
    }

    // Fork issue 371 (D10): a caller that is not the server's own connector
    // never starts a core that never ran, however long its socket is missing,
    // and still starts one that ran and went down (D3).
    #[test]
    fn only_the_first_start_starts_a_core_that_never_ran() {
        let start = Instant::now();
        let mut rule = StartRule::default();
        for millis in [0, 3_000, 5_000, 60_000] {
            assert!(
                rule.should_start(
                    at(start, millis),
                    Some(SocketDown::Missing),
                    FirstStart::Never,
                    false
                )
                .is_none(),
                "{millis} ms"
            );
        }

        rule.connected();
        let lost = at(start, 70_000);
        assert!(rule
            .should_start(lost, Some(SocketDown::Missing), FirstStart::Never, false)
            .is_none());
        assert_eq!(
            rule.should_start(
                at(lost, 3_000),
                Some(SocketDown::Missing),
                FirstStart::Never,
                false
            ),
            Some(StartReason::AfterLoss)
        );
    }

    // Fork issue 639: saved panes that wait start a core that never ran for
    // this server after 30 s down, and only once.
    #[test]
    fn saved_panes_start_a_core_that_never_ran_once_after_thirty_seconds() {
        let start = Instant::now();
        for down in [SocketDown::Missing, SocketDown::Refused] {
            let mut rule = StartRule::default();
            let mut ask =
                |millis, first| rule.should_start(at(start, millis), Some(down), first, false);
            for millis in [0, 10_000, 29_999] {
                assert_eq!(ask(millis, FirstStart::ForSavedPanes), None, "{millis} ms");
            }
            assert_eq!(ask(30_000, FirstStart::Never), None, "no pane waits");
            assert_eq!(
                ask(30_000, FirstStart::ForSavedPanes),
                Some(StartReason::SavedPanes)
            );
            for millis in [33_000, 60_000, 600_000] {
                assert_eq!(ask(millis, FirstStart::ForSavedPanes), None, "{millis} ms");
            }
            assert_eq!(
                ask(700_000, FirstStart::AtOnce),
                Some(StartReason::First),
                "a new pane still starts it"
            );
        }
    }

    // Fork issue 639: not a core a person stopped, not once the guard gave
    // up, and never one that runs but does not answer, which also starts the
    // wait again.
    #[test]
    fn saved_panes_start_no_core_that_was_stopped_given_up_or_only_silent() {
        let start = Instant::now();
        let missing = Some(SocketDown::Missing);
        let saved = FirstStart::ForSavedPanes;

        let mut stopped = StartRule::default();
        stopped.stopped_by_person();
        assert_eq!(stopped.should_start(start, missing, saved, false), None);
        assert_eq!(
            stopped.should_start(at(start, 60_000), missing, saved, false),
            None
        );

        let mut gave_up = StartRule::default();
        assert_eq!(gave_up.should_start(start, missing, saved, true), None);
        assert_eq!(
            gave_up.should_start(at(start, 60_000), missing, saved, true),
            None
        );

        let mut silent = StartRule::default();
        assert_eq!(silent.should_start(start, missing, saved, false), None);
        for millis in [20_000, 40_000] {
            assert_eq!(
                silent.should_start(at(start, millis), None, saved, false),
                None
            );
        }
        assert_eq!(
            silent.should_start(at(start, 50_000), missing, saved, false),
            None
        );
        assert_eq!(
            silent.should_start(at(start, 80_000), missing, saved, false),
            Some(StartReason::SavedPanes)
        );
    }

    // Fork issue 639: once the core has answered, saved panes that still
    // wait follow the rule of a loss.
    #[test]
    fn a_core_that_answered_is_started_for_saved_panes_as_after_a_loss() {
        let start = Instant::now();
        let mut rule = StartRule::default();
        rule.connected();
        let missing = Some(SocketDown::Missing);
        let saved = FirstStart::ForSavedPanes;
        assert_eq!(rule.should_start(start, missing, saved, false), None);
        assert_eq!(
            rule.should_start(at(start, 3_000), missing, saved, false),
            Some(StartReason::AfterLoss)
        );
    }

    // V37 (D3b): a core a person stopped is not started until it answers.
    #[test]
    fn a_core_stopped_by_a_person_is_never_started_until_it_answers() {
        let start = Instant::now();
        let mut rule = StartRule::default();
        rule.connected();
        rule.stopped_by_person();
        assert!(rule
            .should_start(start, Some(SocketDown::Missing), FirstStart::AtOnce, false)
            .is_none());
        assert!(rule
            .should_start(
                at(start, 60_000),
                Some(SocketDown::Missing),
                FirstStart::AtOnce,
                false
            )
            .is_none());
        rule.connected();
        assert!(rule
            .should_start(
                at(start, 61_000),
                Some(SocketDown::Missing),
                FirstStart::AtOnce,
                false
            )
            .is_none());
        assert!(rule
            .should_start(
                at(start, 64_000),
                Some(SocketDown::Missing),
                FirstStart::AtOnce,
                false
            )
            .is_some());
    }

    #[test]
    fn a_guard_that_gave_up_stops_every_start() {
        let start = Instant::now();
        let mut rule = StartRule::default();
        rule.connected();
        assert!(rule
            .should_start(start, Some(SocketDown::Refused), FirstStart::AtOnce, true)
            .is_none());
        assert!(rule
            .should_start(
                at(start, 9_000),
                Some(SocketDown::Refused),
                FirstStart::AtOnce,
                true
            )
            .is_none());
    }

    // V4 (D3a): three bursts in ten minutes give up; events within 2 s are
    // one burst; bursts older than ten minutes do not count.
    #[test]
    fn the_guard_gives_up_on_the_third_burst_in_ten_minutes() {
        let start = Instant::now();
        let mut guard = CoreLossGuard::default();
        assert!(!guard.record(start));
        assert!(!guard.record(at(start, 1_000)), "same burst");
        assert!(!guard.record(at(start, 2_900)), "still the same burst");
        assert!(!guard.record(at(start, 60_000)));
        assert!(guard.record(at(start, 120_000)), "third burst");
        assert!(
            !guard.record(at(start, 180_000)),
            "already given up, said once"
        );

        let mut spread = CoreLossGuard::default();
        for minute in [0, 6, 12, 18] {
            assert!(
                !spread.record(at(start, minute * 60_000)),
                "minute {minute}"
            );
        }
    }
}
