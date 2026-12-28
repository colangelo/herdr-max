//! When a pane's agent changed its state last, and how that outlives the server
//! (fork issue 633).
//!
//! A saved pane carries the change with the state it led to. The next server
//! takes it over only when it finds the agent in that same state: at once, or as
//! the first state it sees in a pane whose program kept running without it.

use std::time::{Duration, Instant};

use super::TerminalState;
use crate::detect::{manifest::agent_state_label, AgentState};

/// How long after a restore the first state of a pane can still be the one it
/// was saved in. Later it is a change of its own.
const TAKE_OVER_WITHIN: Duration = Duration::from_secs(15);

/// The last change of an agent, as a saved pane keeps it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedStateChange {
    /// The state it led to. A label, so a build that does not know it still
    /// reads the session.
    pub state: String,
    /// The server's number of the change.
    pub seq: u64,
    /// When it was, in unix ms.
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestoredStateChange {
    saved: SavedStateChange,
    until: Instant,
}

impl TerminalState {
    pub(crate) fn note_state_change(&mut self, seq: u64) {
        self.restored_state_change = None;
        self.last_agent_state_change_seq = Some(seq);
        self.last_agent_state_change_at_ms = Some(super::state::unix_now_ms());
    }

    pub(crate) fn restore_state_change(&mut self, saved: Option<SavedStateChange>, now: Instant) {
        self.restored_state_change = saved.map(|saved| RestoredStateChange {
            saved,
            until: now + TAKE_OVER_WITHIN,
        });
    }

    /// Takes the saved change over when the agent is in the state it led to.
    pub(crate) fn take_over_state_change(&mut self, now: Instant) -> bool {
        let state = agent_state_label(self.state);
        let restored = self
            .restored_state_change
            .take_if(|restored| restored.saved.state == state && now < restored.until);
        let Some(RestoredStateChange { saved, .. }) = restored else {
            return false;
        };
        self.last_agent_state_change_seq = Some(saved.seq);
        self.last_agent_state_change_at_ms = Some(saved.at_ms);
        true
    }

    /// The number of the saved change, taken over or not.
    pub(crate) fn restored_state_change_seq(&self) -> Option<u64> {
        let restored = self.restored_state_change.as_ref();
        restored.map(|restored| restored.saved.seq)
    }

    pub(crate) fn state_change_for_snapshot(&self) -> Option<SavedStateChange> {
        if let Some(restored) = &self.restored_state_change {
            // Saved again before the agent was seen.
            return (Instant::now() < restored.until).then(|| restored.saved.clone());
        }
        (self.state != AgentState::Unknown).then_some(())?;
        Some(SavedStateChange {
            state: agent_state_label(self.state).to_owned(),
            seq: self.last_agent_state_change_seq?,
            at_ms: self.last_agent_state_change_at_ms?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::TerminalId;

    fn terminal(state: AgentState) -> TerminalState {
        let mut terminal = TerminalState::new(TerminalId::alloc(), "/tmp".into());
        terminal.state = state;
        terminal
    }

    fn saved(state: &str) -> SavedStateChange {
        SavedStateChange {
            state: state.into(),
            seq: 7,
            at_ms: 1_790_000_000_123,
        }
    }

    #[test]
    fn a_change_outlives_the_server_when_its_state_does() {
        let now = Instant::now();
        let mut same = terminal(AgentState::Working);
        same.restore_state_change(Some(saved("working")), now);
        assert!(same.take_over_state_change(now));
        assert_eq!(same.last_agent_state_change_seq, Some(7));
        assert_eq!(same.state_change_for_snapshot(), Some(saved("working")));

        // The restart ended its turn: nothing is known about the state it is in.
        let mut other = terminal(AgentState::Idle);
        other.restore_state_change(Some(saved("working")), now);
        assert!(!other.take_over_state_change(now));
        assert_eq!(other.last_agent_state_change_seq, None);
        // Until the agent is seen again, a second restart keeps what was saved.
        assert_eq!(other.state_change_for_snapshot(), Some(saved("working")));
        other.note_state_change(8);
        other.state = AgentState::Working;
        assert!(!other.take_over_state_change(now), "that is a new turn");
        let next = other.state_change_for_snapshot().expect("a change");
        assert_eq!((next.state.as_str(), next.seq), ("working", 8));

        let mut late = terminal(AgentState::Idle);
        late.restore_state_change(Some(saved("idle")), now);
        assert!(!late.take_over_state_change(now + TAKE_OVER_WITHIN));
    }

    #[test]
    fn a_pane_without_an_agent_saves_no_change() {
        let mut shell = terminal(AgentState::Idle);
        shell.note_state_change(3);
        shell.state = AgentState::Unknown;
        assert_eq!(shell.state_change_for_snapshot(), None);
    }
}
