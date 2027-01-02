//! The agents list: one across every machine of the window.

use super::super::agent_fold::{Fold, FoldLine, Folded, PanelRows};
use super::super::script_view::{agents_in_view, ViewOrder};
use super::motion::{spots, ListKey, RowKey, Spot, Target};
use super::*;
use crate::config::AgentPanelSortConfig;

/// One agent of the list.
pub(in crate::client::shell) struct ListedAgent<'a> {
    pub(in crate::client::shell) machine: Machine<'a>,
    pub(in crate::client::shell) agent: &'a ClientShellAgent,
    pub(in crate::client::shell) jump_index: usize,
    /// Its rank among the pins of its machine.
    pub(in crate::client::shell) pin_rank: Option<usize>,
    /// It has the focus, on the machine the user is on.
    pub(in crate::client::shell) focused: bool,
    facts: Facts,
}

impl<'a> Lists<'a> {
    /// The agents as they are drawn. One of a machine that is not online has a
    /// number after those that a key can reach, and a ghost has none.
    pub(in crate::client::shell) fn agents(&self) -> PanelRows<ListedAgent<'a>> {
        let mut rows = self.sorted_agents();
        let shown = rows.partition_point(|row| row.facts.folded.is_none());
        let mut folded = rows.split_off(shown);
        let motion = &self.config.sort_motion;
        let held = motion.held(&ListKey::Agents).is_some();
        if held || self.agents_move() {
            rows = motion.project(&ListKey::Agents, rows, ListedAgent::key);
        }
        let idle = folded.partition_point(|row| row.facts.folded == Some(Folded::Idle));
        let stopped = folded.split_off(idle);
        if held {
            folded = motion.project(&ListKey::Agents, folded, ListedAgent::key);
        }
        let mut lines = Vec::new();
        let kinds = [
            (Folded::Idle, self.fold, folded),
            (Folded::Stopped, self.stopped, stopped),
        ];
        for (kind, fold, agents) in kinds {
            if !agents.is_empty() && fold != Fold::Off {
                lines.push(FoldLine {
                    kind,
                    at: rows.len(),
                    count: agents.len(),
                    open: fold == Fold::Open,
                });
            }
            if fold != Fold::Closed {
                rows.extend(agents);
            }
        }
        number(&mut rows);
        PanelRows { rows, lines }
    }

    /// Where the agents are that show.
    pub(super) fn drawn_agents(&self) -> HashMap<RowKey, Spot> {
        let rows = self.agents().rows.into_iter();
        spots(rows.map(|row| (row.key(), row.facts.folded == Some(Folded::Idle))))
    }

    /// The agents that a jump key is for, first number first. The ones of a machine
    /// lost a moment ago keep theirs; going there is refused like any way in.
    pub(in crate::client::shell) fn numbered_agents(&self) -> Vec<ListedAgent<'a>> {
        let mut rows = self.agents().rows;
        rows.retain(|row| row.machine.presence.looks_online());
        rows
    }

    /// The agents that a step to the next one can stop at.
    pub(in crate::client::shell) fn reachable_agents(&self) -> Vec<ListedAgent<'a>> {
        let mut rows = self.agents().rows;
        rows.retain(|row| row.machine.presence == Presence::Online);
        rows
    }

    /// The sorted order of the rows that move: those above the lines. A row in
    /// motion never steps through agents that do not show.
    pub(super) fn agents_target(&self) -> Option<Target> {
        self.agents_move().then(|| {
            let rows = self.sorted_agents();
            let shown = rows.iter().filter(|row| row.facts.folded.is_none());
            (ListKey::Agents, shown.map(ListedAgent::key).collect())
        })
    }

    fn agents_move(&self) -> bool {
        self.config.agent_panel_sort == AgentPanelSortConfig::Priority
            && self.config.sort_motion.is_on()
    }

    fn sorted_agents(&self) -> Vec<ListedAgent<'a>> {
        let (agents, view) = agents_in_view(self);
        let mut rows = agents
            .into_iter()
            .filter(|(machine, agent)| machine.holds_agent(agent))
            .enumerate()
            .map(|(own, (machine, agent))| ListedAgent {
                machine,
                agent,
                jump_index: WorkspaceEntry::UNNUMBERED,
                pin_rank: None,
                focused: agent.focused
                    && &self.endpoints[machine.index].endpoint_id == self.active_endpoint_id,
                facts: Facts::of_agent(machine, agent, own),
            })
            .collect::<Vec<_>>();
        let held = self.config.sort_motion.held(&ListKey::Agents);
        for row in &mut rows {
            if let Some(spot) = held.and_then(|held| held.get(&row.key())) {
                row.facts.folded = spot.idle.then_some(Folded::Idle);
                continue;
            }
            // An open fold keeps the focused agent too: the step to the next agent
            // would otherwise move the list under itself.
            let folded = match self.fold {
                Fold::Off => false,
                Fold::Closed => row.facts.is_idle() && !row.focused,
                Fold::Open => row.facts.is_idle(),
            };
            row.facts.folded = folded.then_some(Folded::Idle);
        }
        // No view of a script and no sort is for these.
        let stopped = self.stopped_agents().into_iter().enumerate();
        rows.extend(stopped.map(|(own, (machine, agent))| ListedAgent {
            machine,
            agent,
            jump_index: WorkspaceEntry::UNNUMBERED,
            pin_rank: None,
            focused: false,
            facts: Facts {
                folded: Some(Folded::Stopped),
                ..Facts::of_agent(machine, agent, own)
            },
        }));
        let priority = self.config.agent_panel_sort == AgentPanelSortConfig::Priority;
        let rule = Rule {
            order: (priority && view == ViewOrder::Open).then_some(self.config.agent_panel_order),
            across: true,
        };
        super::sort(&mut rows, &rule, |row| &row.facts);
        rows
    }
}

fn number(rows: &mut [ListedAgent<'_>]) {
    let online = rows.iter().filter(|row| row.facts.presence.looks_online());
    let mut numbers_offline = online.count()..;
    let mut numbers = 0..;
    let mut pins = HashMap::<usize, usize>::new();
    for row in rows {
        let number = match row.facts.presence {
            Presence::Online | Presence::Held => numbers.next(),
            Presence::Away { .. } | Presence::Stopped => None,
            Presence::Offline => numbers_offline.next(),
        };
        row.jump_index = number.unwrap_or(WorkspaceEntry::UNNUMBERED);
        if row.facts.pin.is_some() {
            let rank = pins.entry(row.facts.machine).or_default();
            row.pin_rank = Some(*rank);
            *rank += 1;
        }
    }
}

impl ListedAgent<'_> {
    fn key(&self) -> RowKey {
        let boot = &self.machine.snapshot.boot_id;
        (boot.clone(), self.agent.pane_id.clone())
    }
}
