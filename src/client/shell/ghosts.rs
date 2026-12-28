//! Rows of a machine that is away (`ui.ghosts`, fork issue 630).
//!
//! The window keeps the last snapshot of a machine it lost. This module says how
//! its rows look: for the first seconds as if nothing happened, then dim and
//! marked, then under the rows of the machines that answer.
//!
//! Time comes in from outside: a change of a link's status and [`tick_ghosts`]
//! pass it. A draw reads only what the last of them stored. A link that sleeps
//! (`quiet_reconnect`) keeps its status, so it never gets here.
//!
//! [`tick_ghosts`]: ClientShellState::tick_ghosts

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::agent_identity::{same_agent, AgentTraits};
use super::*;
use crate::api::schema::AgentStatus;
use crate::protocol::ClientShellAgent;

/// How long the rows of a lost machine stay as they were. Most losses, and every
/// update of herdr, end before.
pub(super) const HOLD: Duration = Duration::from_secs(10);
/// When they go under the other rows, under a priority order.
pub(super) const SINK: Duration = Duration::from_secs(60);
/// How long the mark of a row that is back is lit.
pub(super) const LIT: Duration = Duration::from_secs(5);
/// How long after a server started again its agents can turn up one by one.
pub(super) const SEARCH: Duration = Duration::from_secs(60);

/// How the rows of a machine show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Presence {
    Online,
    /// Lost a moment ago: drawn as online.
    Held,
    /// A ghost; `sunk` once it belongs under the online rows.
    Away {
        sunk: bool,
    },
    /// The agent stopped. Only its row in the agents list has this.
    Stopped,
    /// Not online and no ghost: `ui.ghosts` is off, or the window never saw it
    /// online.
    Offline,
}

impl Presence {
    pub(super) fn without_ghosts(status: ClientEndpointStatus) -> Self {
        if status == ClientEndpointStatus::Online {
            Self::Online
        } else {
            Self::Offline
        }
    }

    /// Whether the rows look like those of a machine that answers.
    pub(super) fn looks_online(self) -> bool {
        matches!(self, Self::Online | Self::Held)
    }

    /// Whether the rows are ghosts.
    pub(super) fn is_away(self) -> bool {
        matches!(self, Self::Away { .. })
    }

    /// Whether the rows lose their place among those of other machines. A ghost
    /// does so only in a list sorted `by_state`.
    pub(super) fn is_gone(self, by_state: bool) -> bool {
        match self {
            Self::Online | Self::Held => false,
            Self::Away { sunk } => sunk && by_state,
            Self::Stopped | Self::Offline => true,
        }
    }

    /// Whether the last known state says nothing about now, so its icon stands
    /// still.
    pub(super) fn is_ghost(self) -> bool {
        self.is_away() || self == Self::Stopped
    }
}

/// What the window remembers about the link to one machine.
#[derive(Clone, Debug, Default)]
pub(crate) struct EndpointLink {
    /// When the window reported the link as lost. For a machine it only
    /// [remembers](super::remembered), when it did.
    lost_since: Option<Instant>,
    /// How long before that the machine was seen last.
    lost_before: Duration,
    /// When it was seen last, in unix seconds. The next tick after a loss sets it.
    last_seen: Option<u64>,
    /// How long that was ago at the last tick. `None` while `ui.ghosts` is off.
    away_for: Option<Duration>,
    /// When the loss began that made ghosts of the rows. Set until the machine
    /// sends something again.
    ghosts_since: Option<Instant>,
    /// The agents that are not back yet.
    missing: Option<Missing>,
    /// The panes of the agents that are back, and how long each is lit. The next
    /// tick sets the time.
    lit: HashMap<String, Option<Instant>>,
}

/// The ghosts of a server that started again. It finds its agents one by one.
#[derive(Clone, Debug)]
struct Missing {
    /// What the machine sent before the loss, without the agents that are back.
    before: Box<ClientShellSnapshot>,
    ghosts_since: Instant,
    /// The next tick sets it.
    until: Option<Instant>,
}

impl EndpointLink {
    fn lose(&mut self, now: Instant) {
        self.recall(now, Duration::ZERO);
    }

    /// The machine does not answer at `now`, and was seen last `before` that.
    pub(super) fn recall(&mut self, now: Instant, before: Duration) {
        self.lost_since = Some(now);
        self.lost_before = before;
        self.last_seen = None;
        self.away_for = None;
    }

    pub(super) fn last_seen(&self) -> Option<u64> {
        self.last_seen
    }

    /// Stores when a lost machine was seen last. Soon after the loss, because `now`
    /// stands still while the computer sleeps.
    pub(super) fn note_last_seen(&mut self, now: Instant, wall: SystemTime) {
        if let Some(since) = self.lost_since.filter(|_| self.last_seen.is_none()) {
            let lost = now.saturating_duration_since(since) + self.lost_before;
            let seen = wall.checked_sub(lost).unwrap_or(UNIX_EPOCH);
            let seen = seen.duration_since(UNIX_EPOCH).unwrap_or_default();
            self.last_seen = Some(seen.as_secs());
        }
    }

    fn regain(&mut self, now: Instant) {
        // The last tick can be long ago, as after a sleep.
        if self.away_for.is_some() {
            self.pass(now);
        }
        self.found();
    }

    fn found(&mut self) {
        self.lost_since = None;
        self.last_seen = None;
        self.away_for = None;
    }

    /// Stores how long the machine is away.
    fn pass(&mut self, now: Instant) -> Option<Duration> {
        let since = self.lost_since?;
        let away = now.saturating_duration_since(since);
        if away >= HOLD && self.away_for.is_none_or(|before| before < HOLD) {
            self.ghosts_since = Some(since);
        }
        self.away_for = Some(away);
        Some(away)
    }

    /// Brings the stored state to `now`, and says when it changes next.
    fn refresh(&mut self, on: bool, now: Instant) -> Option<Instant> {
        if !on {
            *self = Self {
                lost_since: self.lost_since,
                lost_before: self.lost_before,
                last_seen: self.last_seen,
                ..Self::default()
            };
            return None;
        }
        self.lit
            .retain(|_, until| *until.get_or_insert(now + LIT) > now);
        if let Some(missing) = &mut self.missing {
            if *missing.until.get_or_insert(now + SEARCH) <= now {
                self.missing = None;
            }
        }
        let away = self.pass(now);
        let next = self.lost_since.zip(away);
        next.map(|(since, away)| since + self.next_change(away))
            .into_iter()
            .chain(self.lit.values().copied().flatten())
            .chain(self.missing.as_ref().and_then(|missing| missing.until))
            .min()
    }

    /// The rows of a machine that is lost for `away`.
    fn ghost(&self, away: Duration) -> Presence {
        Presence::Away {
            sunk: away + self.lost_before >= SINK,
        }
    }

    /// How long after the loss a row that is lost for `away` shows something else.
    fn next_change(&self, away: Duration) -> Duration {
        if away < HOLD {
            return HOLD;
        }
        next_change(away + self.lost_before) - self.lost_before
    }

    /// `away 3m`.
    fn label(&self) -> Option<String> {
        let away = self.away_for.filter(|away| *away >= HOLD)?;
        let away = away + self.lost_before;
        Some(since_label("away", away))
    }
}

/// `away 3m`. The first minute has no number, so a row does not count seconds.
pub(super) fn since_label(what: &str, time: Duration) -> String {
    if time < Duration::from_secs(60) {
        return what.to_owned();
    }
    let time = crate::ui::text::relative_time_label(time.as_secs(), 0);
    format!("{what} {time}")
}

/// How long after a machine was seen last its rows show something else than after
/// `away`.
pub(super) fn next_change(away: Duration) -> Duration {
    const HOUR: u64 = 60 * 60;
    if away < HOLD {
        return HOLD;
    }
    let step = match away.as_secs() {
        0..HOUR => 60,
        HOUR..86_400 => HOUR,
        _ => 24 * HOUR,
    };
    Duration::from_secs((away.as_secs() / step + 1) * step)
}

impl ClientShellEndpoint {
    pub(super) fn presence(&self) -> Presence {
        match self.link.away_for {
            // Not even when it is online: it has not sent anything yet.
            Some(away) if self.remembered.is_some() && away >= HOLD => self.link.ghost(away),
            Some(_) if self.remembered.is_some() => Presence::without_ghosts(self.status),
            Some(_) if self.status == ClientEndpointStatus::Online => Presence::Online,
            Some(away) if away < HOLD => Presence::Held,
            Some(away) => self.link.ghost(away),
            None => Presence::without_ghosts(self.status),
        }
    }

    /// Since when the machine is not there.
    pub(super) fn lost_since(&self) -> Option<Instant> {
        self.link.lost_since
    }

    /// The status its row shows: a machine lost a moment ago still says online.
    pub(super) fn shown_status(&self) -> ClientEndpointStatus {
        if self.presence().looks_online() {
            ClientEndpointStatus::Online
        } else {
            self.status
        }
    }

    /// `away 3m` for a machine whose rows are ghosts.
    pub(super) fn away_label(&self) -> Option<String> {
        let link = Some(&self.link).filter(|_| self.presence().is_away());
        link.and_then(EndpointLink::label)
    }

    /// Whether the mark of this agent is lit: it was away and is back.
    pub(super) fn lights_agent(&self, pane_id: &str) -> bool {
        self.link.lit.contains_key(pane_id)
    }

    /// Whether an agent of this space is back.
    pub(super) fn lights_space(&self, workspace_id: &str) -> bool {
        !self.link.lit.is_empty()
            && self.snapshot.as_deref().is_some_and(|snapshot| {
                snapshot.agents.iter().any(|agent| {
                    agent.workspace_id == workspace_id && self.lights_agent(&agent.pane_id)
                })
            })
    }

    /// Lights the row of an agent that is back. The next tick sets for how long.
    pub(super) fn light(&mut self, pane_id: String) {
        self.link.lit.insert(pane_id, None);
    }

    /// The missing agents that `next` has again: the pane each is in now, and its
    /// state before the loss.
    fn find_missing(&mut self, next: &ClientShellSnapshot) -> HashMap<String, AgentStatus> {
        let mut found = HashMap::new();
        let Some(missing) = &mut self.link.missing else {
            return found;
        };
        let now = next
            .agents
            .iter()
            .map(|agent| AgentTraits::of(&self.endpoint_id, next, agent))
            .collect::<Vec<_>>();
        let before = &missing.before;
        let back = |ghost: &ClientShellAgent| {
            let known = AgentTraits::of(&self.endpoint_id, before, ghost);
            let at = same_agent(&known, &now)?;
            Some((next.agents[at].pane_id.clone(), ghost.agent_status))
        };
        let mut still_missing = Vec::new();
        for ghost in &before.agents {
            match back(ghost) {
                Some((pane_id, status)) => {
                    found.insert(pane_id, status);
                }
                None => still_missing.push(ghost.clone()),
            }
        }
        missing.before.agents = still_missing;
        found
    }
}

impl ClientShellState {
    /// Lights the ghosts that `next` has again, and returns them as the pane each is
    /// in now with its state before the loss. Empty for a loss too short to make
    /// ghosts. A server that started again can have more of them in a later snapshot.
    pub(super) fn take_returned(
        &mut self,
        index: usize,
        next: &ClientShellSnapshot,
    ) -> HashMap<String, AgentStatus> {
        let endpoint = &mut self.endpoints[index];
        let remembered = endpoint.remembered.take();
        if remembered.is_some() && endpoint.status == ClientEndpointStatus::Online {
            endpoint.link.found();
        }
        if let Some(ghosts_since) = endpoint.link.ghosts_since.take() {
            let remembered = remembered.map(|remembered| remembered.snapshot);
            let before = endpoint.snapshot.clone().or(remembered);
            endpoint.link.missing = before.map(|before| Missing {
                before,
                ghosts_since,
                until: None,
            });
        }
        let returned = endpoint.find_missing(next);
        let Some(missing) = &endpoint.link.missing else {
            return returned;
        };
        if missing.until.is_none() || !returned.is_empty() {
            // The next tick sets the times, and is due at once.
            self.ghost_deadline = Some(missing.ghosts_since);
        }
        if missing.before.boot_id == next.boot_id || missing.before.agents.is_empty() {
            endpoint.link.missing = None;
        }
        let lit = returned.keys().map(|pane_id| (pane_id.clone(), None));
        endpoint.link.lit.extend(lit);
        returned
    }

    /// The link of a machine changed from `before` to its present status.
    pub(super) fn note_link_status(
        &mut self,
        index: usize,
        before: ClientEndpointStatus,
        now: Instant,
    ) {
        let endpoint = &mut self.endpoints[index];
        match (before, endpoint.status) {
            (_, ClientEndpointStatus::Disabled) => {
                endpoint.link = EndpointLink::default();
                endpoint.remembered = None;
            }
            (ClientEndpointStatus::Online, ClientEndpointStatus::Online) => return,
            // What it sends makes it return.
            (_, _) if endpoint.remembered.is_some() => {}
            (_, ClientEndpointStatus::Online) => endpoint.link.regain(now),
            // Without a snapshot there are no rows to keep.
            (ClientEndpointStatus::Online, _) if endpoint.snapshot.is_some() => {
                endpoint.link.lose(now);
            }
            _ => return,
        }
        self.refresh_ghosts(now);
    }

    /// Brings every machine that is away to `now`. Also after a change of
    /// `ui.ghosts`.
    pub(super) fn refresh_ghosts(&mut self, now: Instant) {
        let on = self.config.ghosts.on();
        for endpoint in self.endpoints.iter_mut().filter(|_| !on) {
            if endpoint.remembered.take().is_some() {
                endpoint.link = EndpointLink::default();
            }
        }
        self.ghost_deadline = self
            .endpoints
            .iter_mut()
            .filter_map(|endpoint| endpoint.link.refresh(on, now))
            .min();
    }

    /// Returns true when a row shows something else than before. Does nothing
    /// while no machine is away.
    pub(crate) fn tick_ghosts(&mut self, now: Instant) -> bool {
        if self.ghost_deadline.is_none_or(|deadline| now < deadline) {
            return false;
        }
        self.refresh_ghosts(now);
        true
    }
}

/// Whether an agent that went away in this state has news when it is idle now:
/// a turn or a question ended unseen, or was not looked at before.
pub(super) fn had_news(before: AgentStatus) -> bool {
    matches!(
        before,
        AgentStatus::Working | AgentStatus::Blocked | AgentStatus::Done
    )
}

/// Whether `label` leaves room for a name in a row of `width`.
pub(super) fn label_fits(label: &str, width: u16) -> bool {
    const NAME: u16 = 10;
    width >= render::display_width(label).saturating_add(NAME)
}

/// The mark of a row that is back.
pub(super) fn lit_mark(palette: &Palette) -> Style {
    Style::default()
        .fg(palette.panel_bg)
        .bg(palette.accent)
        .add_modifier(Modifier::BOLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_change_is_the_next_one_that_shows() {
        let at = |secs| next_change(Duration::from_secs(secs)).as_secs();
        assert_eq!(at(0), 10);
        assert_eq!(at(9), 10);
        assert_eq!(at(10), 60);
        assert_eq!(at(60), 120);
        assert_eq!(at(3_599), 3_600);
        assert_eq!(at(3_600), 7_200);
        assert_eq!(at(90_000), 172_800);
    }
}
