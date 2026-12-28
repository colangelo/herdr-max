//! The order of the spaces and agents lists (fork issue 633).
//!
//! Every list goes the same way: the [`Facts`] of a row, [`place`], the sort,
//! the fold of the idle agents, the [motion](SortMotion), the jump numbers. What
//! comes out of [`Lists`] is what is drawn. Keys, clicks and the search read the
//! same rows, so they cannot disagree with the screen.
//!
//! The lists are client presentation only. They read the cached snapshots, take
//! no lock and do no I/O.

use std::cmp::Reverse;

use super::agent_fold::IdleFold;
use super::state_presentation::Background;
use super::*;
use crate::api::schema::AgentStatus;
use crate::config::StatusOrder;
use crate::protocol::ClientShellAgent;

mod agents;
mod motion;
mod spaces;
#[cfg(test)]
mod tests;

pub(super) use motion::SortMotion;
pub(super) use spaces::{machine_spaces, CollapsedGroups, ListedSpace};

/// What the lists of a window are made of.
#[derive(Clone, Copy)]
pub(super) struct Lists<'a> {
    pub(super) endpoints: &'a [ClientShellEndpoint],
    pub(super) active_endpoint_id: &'a ClientEndpointId,
    /// The picture that a window on one machine shows. The machine can have sent a
    /// newer one. `None` in a window that lists its machines.
    pub(super) shown: Option<&'a ClientShellSnapshot>,
    pub(super) config: &'a ClientShellConfig,
    pub(super) collapsed: CollapsedGroups<'a>,
    pub(super) fold: IdleFold,
}

/// One machine with what it sent.
#[derive(Clone, Copy)]
pub(super) struct Machine<'a> {
    /// Its place among the machines.
    pub(super) index: usize,
    pub(super) snapshot: &'a ClientShellSnapshot,
    pub(super) online: bool,
    /// When this window saw the changes of its agents. `None` in a list of this
    /// machine alone: there the numbers of its server say the same.
    seen: Option<&'a HashMap<u64, u64>>,
}

impl<'a> Machine<'a> {
    fn alone(snapshot: &'a ClientShellSnapshot) -> Self {
        Self {
            index: 0,
            snapshot,
            online: true,
            seen: None,
        }
    }
}

impl<'a> Lists<'a> {
    /// The machine at `index`, when it has sent something.
    pub(super) fn machine(&self, index: usize) -> Option<Machine<'a>> {
        if let Some(shown) = self.shown {
            return Some(Machine::alone(shown));
        }
        let endpoint = &self.endpoints[index];
        Some(Machine {
            index,
            snapshot: endpoint.snapshot.as_deref()?,
            online: self.is_online(index),
            seen: Some(&endpoint.changes_seen),
        })
    }

    fn is_online(&self, index: usize) -> bool {
        self.endpoints[index].status == ClientEndpointStatus::Online
    }

    pub(super) fn machines(self) -> impl Iterator<Item = Machine<'a>> {
        (0..self.endpoints.len()).filter_map(move |index| self.machine(index))
    }
}

/// Why a row stands where it stands, the first part of a list first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Part {
    /// The space with number 0.
    Zero,
    Pinned,
    /// Its state, or without an order by state its own place.
    Listed,
    /// Its machine does not answer.
    Away,
}

/// What decides the place of a row. A space takes the state of its best agent, a
/// worktree group that of its best space.
#[derive(Clone, Copy, Debug)]
pub(super) struct Facts {
    zero: bool,
    /// The place among the pins of its machine.
    pin: Option<u64>,
    /// `Done` is an agent that nobody has looked at since it finished.
    status: AgentStatus,
    background: Background,
    changed: Changed,
    /// The place of its machine among the machines.
    machine: usize,
    online: bool,
    /// In the line of folded idle agents.
    folded: bool,
    /// The place in its list without any sort.
    own: u64,
}

/// When an agent changed last, the latest change being the greatest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Changed {
    seen: Seen,
    /// The counter of the agent's server.
    seq: u64,
}

/// What this window knows about the time of a change. Agents of several machines
/// compare by it, because their servers count each for themselves. For those of
/// one machine it says the same as the counter of the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Seen {
    /// The agent never changed.
    Never,
    /// Before the first look at the machine at this place. Nothing says which of
    /// two machines changed last; the later one goes first, whichever answered
    /// first, so that a new window has the same order each time.
    Before(usize),
    /// The number this window gave the change.
    At(u64),
}

impl Changed {
    const NEVER: Self = Self {
        seen: Seen::Never,
        seq: 0,
    };

    fn of(machine: Machine<'_>, seq: u64) -> Self {
        let at = machine.seen.and_then(|seen| seen.get(&seq));
        let seen = match (seq, at) {
            (0, _) => Seen::Never,
            (_, Some(at)) => Seen::At(*at),
            (_, None) => Seen::Before(machine.index),
        };
        Self { seen, seq }
    }
}

/// How one list sorts.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rule {
    /// Sort by state in this order. `None`: every row keeps its own place.
    order: Option<StatusOrder>,
    /// The list is one of several machines. Those that do not answer are last, and
    /// their pins do not count.
    across: bool,
}

/// The place of a row. A list is its rows sorted by this and by nothing else.
/// The order of the fields is the order they compare in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place {
    folded: bool,
    pub(super) part: Part,
    slot: u8,
    seen: Reverse<Seen>,
    machine: usize,
    seq: Reverse<u64>,
    own: u64,
}

pub(super) fn place(facts: &Facts, rule: &Rule) -> Place {
    let away = rule.across && !facts.online;
    let listed = Place {
        folded: facts.folded,
        part: Part::Listed,
        slot: 0,
        seen: Reverse(Seen::Never),
        machine: facts.machine,
        seq: Reverse(0),
        own: facts.own,
    };
    let lead = |part, own| Place {
        part,
        own,
        ..listed
    };
    match (facts.pin, rule.order) {
        _ if facts.zero => lead(Part::Zero, 0),
        (Some(pin), _) if !away => lead(Part::Pinned, pin),
        (_, Some(order)) => Place {
            part: if away { Part::Away } else { Part::Listed },
            slot: super::state_presentation::row_rank(&order, facts.status, facts.background),
            seen: Reverse(facts.changed.seen),
            seq: Reverse(facts.changed.seq),
            ..listed
        },
        // Its own place says it all, also in a view that mixes the machines.
        (_, None) => Place {
            machine: 0,
            ..listed
        },
    }
}

impl Facts {
    fn of_agent(machine: Machine<'_>, agent: &ClientShellAgent, own: usize) -> Self {
        Self {
            zero: false,
            pin: super::pins::pane_pin(machine.snapshot, &agent.pane_id),
            status: agent.agent_status,
            background: Background::from_snapshot(machine.snapshot, &agent.pane_id),
            changed: Changed::of(machine, agent.state_change_seq),
            machine: machine.index,
            online: machine.online,
            folded: false,
            own: own as u64,
        }
    }

    /// Whether the agent is idle and seen with nothing of it left running, and is
    /// not pinned. The line of idle agents takes these.
    fn is_idle(&self) -> bool {
        self.online
            && self.status == AgentStatus::Idle
            && !self.background.active()
            && self.pin.is_none()
    }
}

/// Sorts `rows` by their places.
fn sort<T>(rows: &mut [T], rule: &Rule, facts: impl Fn(&T) -> &Facts) {
    #[cfg(test)]
    tests::SORTS.set(tests::SORTS.get() + 1);
    rows.sort_by_cached_key(|row| place(facts(row), rule));
}

impl ClientShellState {
    /// The lists as they are drawn now. The mobile switcher shows every space and
    /// every agent, and so do the results of a search with the agents.
    pub(super) fn lists(&self) -> Lists<'_> {
        let narrow = self.mobile_layout_active();
        let every_agent = narrow || self.search_result_scroll().is_some();
        Lists {
            endpoints: &self.endpoints,
            active_endpoint_id: &self.active_endpoint_id,
            shown: self
                .snapshot
                .as_deref()
                .filter(|_| !self.multi_endpoint_active()),
            config: &self.config,
            collapsed: if narrow {
                CollapsedGroups::None
            } else {
                self.collapsed_groups()
            },
            fold: if every_agent {
                IdleFold::Off
            } else {
                self.config.idle_fold()
            },
        }
    }

    pub(super) fn collapsed_groups(&self) -> CollapsedGroups<'_> {
        CollapsedGroups::Of {
            local: &self.collapsed_groups,
            remote: &self.remote_collapsed_groups,
        }
    }
}
