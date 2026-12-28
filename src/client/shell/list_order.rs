//! The order of the spaces and agents lists (fork issue 633).
//!
//! Every list goes the same way: the [`Facts`] of a row, [`place`], the sort,
//! the fold of the idle agents, the [motion](SortMotion), the jump numbers. Before
//! the sort, what the chosen [superspace](super::superspaces) does not hold is left
//! out, and so are the stopped agents it does not hold. What
//! comes out of [`Lists`] is what is drawn. Keys, clicks and the search read the
//! same rows, so they cannot disagree with the screen.
//!
//! The lists are client presentation only. They read the cached snapshots, take
//! no lock and do no I/O.

use std::cmp::Reverse;

use super::agent_fold::{Fold, Folded};
use super::ghosts::Presence;
use super::state_presentation::Background;
use super::superspaces::Held;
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
pub(super) use spaces::{held_spaces, machine_spaces, CollapsedGroups, ListedSpace};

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
    /// How the idle agents show.
    pub(super) fold: Fold,
    /// How the agents that stopped show.
    pub(super) stopped: Fold,
    /// Whether the rows of a machine that is away can be ghosts. The narrow layout
    /// has none.
    pub(super) ghosts: bool,
    /// The place of the superspace whose members are listed. `None`: everything.
    pub(super) superspace: Option<usize>,
}

/// One machine with what it sent.
#[derive(Clone, Copy)]
pub(super) struct Machine<'a> {
    /// Its place among the machines.
    pub(super) index: usize,
    pub(super) snapshot: &'a ClientShellSnapshot,
    pub(super) presence: Presence,
    /// When its agents changed. `None` in a list of this machine alone: there the
    /// numbers of its server say the same.
    times: Option<&'a super::change_times::ChangeTimes>,
    /// What the chosen superspace holds of it. `None`: everything.
    held: Option<Held<'a>>,
}

impl<'a> Machine<'a> {
    fn alone(snapshot: &'a ClientShellSnapshot, held: Option<Held<'a>>) -> Self {
        Self {
            index: 0,
            snapshot,
            presence: Presence::Online,
            times: None,
            held,
        }
    }

    fn holds_agent(&self, agent: &ClientShellAgent) -> bool {
        self.held.is_none_or(|held| held.agent(&agent.pane_id))
    }

    fn holds_space(&self, workspace: &crate::protocol::ClientShellWorkspace) -> bool {
        self.held
            .is_none_or(|held| held.space(&workspace.workspace_id))
    }
}

impl<'a> Lists<'a> {
    /// The machine at `index`, when there is something to list of it.
    pub(super) fn machine(&self, index: usize) -> Option<Machine<'a>> {
        let endpoint = &self.endpoints[index];
        let held = endpoint.held(self.superspace);
        if let Some(shown) = self.shown {
            return Some(Machine::alone(shown, held));
        }
        let snapshot = if self.ghosts {
            endpoint.listed_snapshot()
        } else {
            endpoint.snapshot.as_deref()
        };
        Some(Machine {
            index,
            snapshot: snapshot?,
            presence: self.presence(index),
            times: Some(endpoint.listed_change_times()),
            held,
        })
    }

    fn presence(&self, index: usize) -> Presence {
        let endpoint = &self.endpoints[index];
        if self.ghosts {
            endpoint.presence()
        } else {
            Presence::without_ghosts(endpoint.status)
        }
    }

    /// The machine at `index` with its agents that stopped.
    pub(super) fn stopped_machine(&self, index: usize) -> Option<Machine<'a>> {
        let endpoint = &self.endpoints[index];
        let stopped = endpoint.stopped_rows().filter(|_| self.ghosts)?;
        Some(Machine {
            index,
            snapshot: &stopped.rows.snapshot,
            presence: Presence::Stopped,
            times: Some(&stopped.rows.change_times),
            held: endpoint.held_stopped(self.superspace),
        })
    }

    /// The agents that stopped, on every machine, the last one first.
    fn stopped_agents(&self) -> Vec<(Machine<'a>, &'a ClientShellAgent)> {
        let endpoints = self.endpoints.iter().enumerate();
        let mut agents = endpoints
            .filter_map(|(index, endpoint)| {
                Some((self.stopped_machine(index)?, endpoint.stopped_rows()?))
            })
            .flat_map(|(machine, stopped)| {
                let agents = machine.snapshot.agents.iter();
                let agents = agents.filter(move |agent| machine.holds_agent(agent));
                agents.map(move |agent| (stopped.since(&agent.pane_id), (machine, agent)))
            })
            .collect::<Vec<_>>();
        agents.sort_by_key(|(since, _)| Reverse(*since));
        agents.into_iter().map(|(_, agent)| agent).collect()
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
    /// Its machine does not answer, and its rows do not hold their place.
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
    presence: Presence,
    /// In the fold of a line, open or not.
    folded: Option<Folded>,
    /// The place in its list without any sort.
    own: u64,
}

/// When an agent changed last, the latest change being the greatest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Changed {
    when: When,
    /// The number its server gave the change.
    seq: u64,
}

/// What this window knows about the time of a change. Agents of several machines
/// compare by it, because their servers count each for themselves. For those of
/// one machine it never disagrees with the numbers of the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum When {
    /// The agent never changed.
    Never,
    /// Before the first look at the machine at this place, whose server does not
    /// send the time. Nothing says which of two machines changed last; the later
    /// one goes first, whichever answered first, so that a new window has the
    /// same order each time.
    Before(usize),
    /// At this time, in unix ms.
    At(i64),
}

impl Changed {
    const NEVER: Self = Self {
        when: When::Never,
        seq: 0,
    };

    fn of(machine: Machine<'_>, seq: u64) -> Self {
        let at = machine.times.and_then(|times| times.get(&seq));
        let when = match (seq, at) {
            (0, _) => When::Never,
            (_, Some(at)) => When::At(*at),
            (_, None) => When::Before(machine.index),
        };
        Self { when, seq }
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

impl Rule {
    /// Whether the rows of a machine lose their place.
    fn drops(&self, presence: Presence) -> bool {
        self.across && presence.is_gone(self.order.is_some())
    }
}

/// The place of a row. A list is its rows sorted by this and by nothing else.
/// The order of the fields is the order they compare in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place {
    folded: Option<Folded>,
    pub(super) part: Part,
    slot: u8,
    when: Reverse<When>,
    machine: usize,
    seq: Reverse<u64>,
    own: u64,
}

pub(super) fn place(facts: &Facts, rule: &Rule) -> Place {
    let away = rule.drops(facts.presence);
    let listed = Place {
        folded: facts.folded,
        part: Part::Listed,
        slot: 0,
        when: Reverse(When::Never),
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
        // The one that stopped last is first, whatever the list sorts by.
        _ if facts.presence == Presence::Stopped => Place {
            machine: 0,
            ..listed
        },
        _ if facts.zero => lead(Part::Zero, 0),
        (Some(pin), _) if !away => lead(Part::Pinned, pin),
        (_, Some(order)) => Place {
            part: if away { Part::Away } else { Part::Listed },
            slot: super::state_presentation::row_rank(&order, facts.status, facts.background),
            when: Reverse(facts.changed.when),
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
            presence: machine.presence,
            folded: None,
            own: own as u64,
        }
    }

    /// Whether the agent is idle and seen with nothing of it left running, and is
    /// not pinned. The line of idle agents takes these.
    fn is_idle(&self) -> bool {
        self.presence.looks_online()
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
                Fold::Off
            } else {
                self.config.idle_fold()
            },
            stopped: if every_agent {
                Fold::Off
            } else {
                self.config.stopped_fold()
            },
            ghosts: !narrow,
            superspace: self.shown_superspace(),
        }
    }

    pub(super) fn collapsed_groups(&self) -> CollapsedGroups<'_> {
        CollapsedGroups::Of {
            local: &self.collapsed_groups,
            remote: &self.remote_collapsed_groups,
        }
    }
}
