//! When each change of an agent was, as well as this window can tell (fork issue
//! 633).
//!
//! The lists across machines compare agents by these times. Three rules keep
//! them usable whatever a server sends:
//!
//! - They never disagree with the numbers a server gives its changes. A later
//!   number never has an earlier time.
//! - No time is after now. A clock that is ahead by more than [`SKEW`] is wrong,
//!   and what it says is ignored.
//! - A change that arrives without a usable time while the window looks is now.

use std::collections::BTreeMap;

use super::*;

/// By how much the clocks of two machines may differ and still count as right.
const SKEW_MS: i64 = 60_000;

/// The server's number of a change against its time in unix ms. A change is
/// absent when nothing says when it was.
pub(super) type ChangeTimes = BTreeMap<u64, i64>;

/// The times of the changes in `snapshot`. `before` is the last picture of the
/// same server with its times.
pub(super) fn change_times(
    before: Option<(&ClientShellSnapshot, &ChangeTimes)>,
    snapshot: &ClientShellSnapshot,
    now: i64,
) -> ChangeTimes {
    let sent = snapshot
        .resource_facts
        .as_ref()
        .and_then(|facts| facts.agent_changed_at.as_ref());
    let changes = snapshot
        .agents
        .iter()
        .filter(|agent| agent.state_change_seq > 0)
        .map(|agent| {
            let at = sent.and_then(|sent| sent.get(&agent.pane_id)).copied();
            let usable = at.filter(|at| at.saturating_sub(now) <= SKEW_MS);
            (agent.state_change_seq, usable)
        })
        .collect::<BTreeMap<_, _>>();
    let none = ChangeTimes::new();
    let known = before.map_or(&none, |(_, known)| known);
    let looked_until = before.map(|(snapshot, _)| {
        let changes = snapshot.agents.iter().map(|agent| agent.state_change_seq);
        changes.max().unwrap_or_default()
    });

    let mut times = ChangeTimes::new();
    // From the latest: a change was not after those that followed it.
    let mut followed_by = now;
    for (&change, &sent) in changes.iter().rev() {
        let time = if let Some(known) = known.get(&change) {
            *known
        } else if let Some(sent) = sent {
            let earlier = known.range(..change).next_back();
            let earlier = earlier.map_or(i64::MIN, |(_, time)| *time);
            sent.min(followed_by).max(earlier)
        } else if looked_until.is_some_and(|until| change > until) {
            followed_by
        } else {
            continue;
        };
        times.insert(change, time);
        followed_by = time;
    }
    // One without a time was at least not before the last one that has one.
    let mut last = None;
    for &change in changes.keys() {
        match (times.get(&change), last) {
            (Some(time), _) => last = Some(*time),
            (None, Some(time)) => {
                times.insert(change, time);
            }
            (None, None) => {}
        }
    }
    times
}

/// The time now, and later than every one in `times`, so that two changes that
/// arrive one after the other keep that order.
pub(super) fn now_after<'a>(times: impl Iterator<Item = &'a ChangeTimes>) -> i64 {
    let last = times.flat_map(|times| times.values()).max();
    let clock = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        });
    last.map_or(clock, |last| clock.max(last.saturating_add(1)))
}

#[cfg(test)]
mod tests {
    use super::super::tests::background_order::machine;
    use super::*;

    const NOW: i64 = 1_790_000_000_000;
    const HOUR: i64 = 3_600_000;

    /// Agents as (number of the last change, its time).
    fn sent(changes: &[(u64, Option<i64>)]) -> ClientShellSnapshot {
        let names = changes.iter().map(|(seq, _)| format!("pane-{seq}"));
        let names = names.collect::<Vec<_>>();
        let agents = names.iter().zip(changes);
        let agents = agents
            .map(|(name, (seq, _))| (name.as_str(), crate::api::schema::AgentStatus::Idle, *seq));
        let mut snapshot = machine("boot", &agents.collect::<Vec<_>>(), "");
        let times = names.iter().zip(changes);
        let times = times.filter_map(|(name, (_, time))| Some((name.clone(), (*time)?)));
        let facts = snapshot.resource_facts.get_or_insert_default();
        facts.agent_changed_at = Some(times.collect());
        snapshot
    }

    fn first(changes: &[(u64, Option<i64>)]) -> Vec<(u64, i64)> {
        change_times(None, &sent(changes), NOW)
            .into_iter()
            .collect()
    }

    #[test]
    fn a_window_takes_the_times_of_the_server() {
        let changes = [(1, Some(NOW - HOUR)), (4, Some(NOW - 5)), (0, None)];
        assert_eq!(first(&changes), [(1, NOW - HOUR), (4, NOW - 5)]);
        assert_eq!(first(&[(1, None), (4, None)]), [], "an older server");
    }

    #[test]
    fn a_time_never_disagrees_with_the_number() {
        // The clock was set back between the two changes.
        let changes = [(1, Some(NOW - 5)), (2, Some(NOW - HOUR))];
        assert_eq!(first(&changes), [(1, NOW - HOUR), (2, NOW - HOUR)]);
        let changes = [(1, None), (2, Some(NOW - 9)), (3, None), (4, Some(NOW))];
        assert_eq!(first(&changes), [(2, NOW - 9), (3, NOW - 9), (4, NOW)]);
    }

    #[test]
    fn a_clock_that_is_ahead_says_nothing() {
        assert_eq!(first(&[(1, Some(NOW + 2_000))]), [(1, NOW)], "some seconds");
        assert_eq!(first(&[(1, Some(NOW + 3 * HOUR))]), []);
        // A change while the window looks is now, and is overtaken by the next.
        let before = sent(&[(1, Some(NOW + 3 * HOUR))]);
        let next = sent(&[(1, Some(NOW + 3 * HOUR)), (2, Some(NOW + 4 * HOUR))]);
        let times = change_times(Some((&before, &ChangeTimes::new())), &next, NOW);
        assert_eq!(times, ChangeTimes::from([(2, NOW)]));
        assert!(now_after([&times].into_iter()) > NOW);
    }

    #[test]
    fn a_change_keeps_its_time_and_a_new_one_is_later() {
        let before = sent(&[(3, None), (5, Some(NOW - 9))]);
        let known = change_times(None, &before, NOW);
        // The clock of the server is hours behind now.
        let next = sent(&[
            (3, None),
            (5, Some(NOW - 9)),
            (6, Some(NOW - HOUR)),
            (7, None),
        ]);
        assert_eq!(
            change_times(Some((&before, &known)), &next, NOW + 1),
            ChangeTimes::from([(5, NOW - 9), (6, NOW - 9), (7, NOW + 1)])
        );
        // An agent found again in the state it was saved in has an older number.
        let next = sent(&[(4, Some(NOW - HOUR)), (5, Some(NOW - 9))]);
        assert_eq!(
            change_times(Some((&before, &known)), &next, NOW + 1),
            ChangeTimes::from([(4, NOW - HOUR), (5, NOW - 9)])
        );
    }
}
