//! The spaces lists: one per machine, or with `ui.spaces_grouping = "merged"`
//! one across the machines that are online (fork issue 420) and one for each
//! machine that is not. A machine that is away can have its spaces in the first
//! one and its own row without them.

use super::motion::{spots, ListKey, RowKey, Spot, Target};
use super::*;
use crate::protocol::ClientShellWorkspace;

/// Which worktree groups are collapsed, on each machine.
#[derive(Clone, Copy)]
pub(in crate::client::shell) enum CollapsedGroups<'a> {
    /// Every group shows its spaces, as in the mobile switcher.
    None,
    Of {
        local: &'a HashSet<String>,
        remote: &'a HashMap<ClientEndpointId, HashSet<String>>,
    },
}

impl<'a> CollapsedGroups<'a> {
    fn of(self, endpoint_id: &ClientEndpointId) -> Option<&'a HashSet<String>> {
        match self {
            Self::None => None,
            Self::Of { local, .. } if endpoint_id.is_local() => Some(local),
            Self::Of { remote, .. } => remote.get(endpoint_id),
        }
    }
}

/// One drawn space. The jump number is `entry.visible_index`.
#[derive(Clone, Copy)]
pub(in crate::client::shell) struct ListedSpace<'a> {
    pub(in crate::client::shell) machine: Machine<'a>,
    pub(in crate::client::shell) entry: WorkspaceEntry,
}

impl<'a> ListedSpace<'a> {
    pub(in crate::client::shell) fn workspace(&self) -> &'a ClientShellWorkspace {
        &self.machine.snapshot.workspaces[self.entry.index]
    }
}

/// One of the lists of a window.
pub(in crate::client::shell) struct SpaceList<'a> {
    /// The place of the machine whose row the list is under. `None` for the list
    /// across machines.
    pub(in crate::client::shell) machine: Option<usize>,
    lists: Lists<'a>,
}

/// A top-level space with the indented spaces under it, which sorts and moves as
/// one.
struct Unit<'a> {
    machine: Machine<'a>,
    facts: Facts,
    key: String,
    entries: Vec<WorkspaceEntry>,
    /// The chosen superspace holds one of its spaces.
    held: bool,
}

/// A list in sorted order, before its motion and its numbers.
struct Sorted<'a> {
    units: Vec<Unit<'a>>,
    list: ListKey,
    /// Its re-sorts are in motion.
    moves: bool,
}

/// The spaces of one machine as they are drawn in its own list.
pub(in crate::client::shell) fn machine_spaces(
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    collapsed: Option<&HashSet<String>>,
) -> Vec<WorkspaceEntry> {
    held_spaces(snapshot, config, collapsed, None)
}

/// Those of them that a superspace holds.
pub(in crate::client::shell) fn held_spaces(
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    collapsed: Option<&HashSet<String>>,
    held: Option<Held<'_>>,
) -> Vec<WorkspaceEntry> {
    let sorted = sorted_machine(Machine::alone(snapshot, held), config, collapsed);
    let rows = shown(sorted, config).into_iter();
    rows.map(|row| row.entry).collect()
}

impl<'a> Lists<'a> {
    /// Whether the spaces are one list across machines.
    pub(in crate::client::shell) fn merged(&self) -> bool {
        self.endpoints.len() > 1
            && self.config.spaces_grouping == crate::config::SpacesGroupingConfig::Merged
    }

    /// The lists of spaces, first list first. In a merged sidebar that is the one
    /// across machines, then one without numbers per machine that is not online.
    pub(in crate::client::shell) fn spaces(self) -> impl Iterator<Item = SpaceList<'a>> {
        let merged = self.merged();
        let answers = move |index: usize| {
            let machine = self.machine(index);
            machine.is_some_and(|machine| machine.presence.looks_online())
        };
        let own = move |index: &usize| !(merged && answers(*index)) && self.shows(*index);
        let machines = (0..self.endpoints.len()).filter(own).map(Some);
        merged
            .then_some(None)
            .into_iter()
            .chain(machines)
            .map(move |machine| SpaceList {
                machine,
                lists: self,
            })
    }

    /// Whether the row of a machine shows. One of which the chosen superspace holds
    /// nothing has none, but for the active one with a space numbered 0 that is a guest
    /// there.
    fn shows(&self, index: usize) -> bool {
        let endpoint = &self.endpoints[index];
        let Some(held) = endpoint.held(self.superspace) else {
            return true;
        };
        // The number 0 of this machine is a guest in a superspace of folders only.
        let zero = || {
            if self
                .superspace
                .is_some_and(|place| self.config.superspaces.names_machines(place))
            {
                return false;
            }
            let name = self.config.spaces.zero.as_deref();
            let machine = self.machine(index).filter(|_| !self.merged());
            name.zip(machine).is_some_and(|(name, machine)| {
                let mut spaces = machine.snapshot.workspaces.iter();
                spaces.any(|space| {
                    let id = &space.workspace_id;
                    space.label == name
                        && super::super::pins::workspace_pin(machine.snapshot, id).is_some()
                })
            })
        };
        held.some() || (&endpoint.endpoint_id == self.active_endpoint_id && zero())
    }

    /// How many spaces the lists have, with those that a collapsed group or a folded
    /// machine hides: all of them, or in the list under the row of `machine`.
    pub(in crate::client::shell) fn space_count(self, machine: Option<usize>) -> usize {
        let lists = Self {
            collapsed: CollapsedGroups::None,
            ..self
        };
        lists
            .spaces()
            .filter(|list| machine.is_none() || list.machine == machine)
            .map(|list| list.rows().len())
            .sum()
    }

    /// The rows of the one list across machines, where the numbers say what a jump
    /// key does. `None` when each machine has a list of its own.
    pub(in crate::client::shell) fn merged_spaces(self) -> Option<Vec<ListedSpace<'a>>> {
        let list = SpaceList {
            machine: None,
            lists: self,
        };
        self.merged().then(|| list.rows())
    }

    /// The rows of [`spaces`](Self::spaces) that a step to the next one can stop at.
    pub(in crate::client::shell) fn reachable_spaces(self) -> Vec<ListedSpace<'a>> {
        let mut rows = self
            .spaces()
            .filter(|list| list.machine.is_none_or(|index| self.answers(index)))
            .flat_map(|list| list.rows())
            .collect::<Vec<_>>();
        rows.retain(|row| self.answers(row.machine.index));
        rows
    }

    fn answers(&self, index: usize) -> bool {
        self.presence(index) == Presence::Online
    }

    /// The sorted order of every list whose re-sorts are in motion.
    pub(super) fn spaces_targets(self) -> Vec<Target> {
        let mut targets = Vec::<Target>::new();
        for list in self.spaces() {
            let sorted = list.sorted();
            // Two links can lead to one server.
            let known = |key: &ListKey| targets.iter().any(|(known, _)| known == key);
            if sorted.moves && !known(&sorted.list) {
                let moving = sorted.units.iter().filter(|unit| !unit.facts.zero);
                let moving = moving.map(Unit::key).collect();
                targets.push((sorted.list, moving));
            }
        }
        targets
    }

    /// Where the spaces of every list are, a worktree group as one.
    pub(super) fn drawn_spaces(self) -> HashMap<ListKey, HashMap<RowKey, Spot>> {
        let lists = self.spaces().map(|list| {
            let sorted = list.sorted();
            let list = sorted.list.clone();
            let units = in_drawn_order(sorted, self.config).into_iter();
            (list, spots(units.map(|unit| (unit.key(), false))))
        });
        lists.collect()
    }
}

impl<'a> SpaceList<'a> {
    /// The rows as they are drawn.
    pub(in crate::client::shell) fn rows(&self) -> Vec<ListedSpace<'a>> {
        let mut rows = shown(self.sorted(), self.lists.config);
        if self.machine.is_some() && self.lists.merged() {
            for row in &mut rows {
                row.entry.visible_index = WorkspaceEntry::UNNUMBERED;
            }
        }
        rows
    }

    fn sorted(&self) -> Sorted<'a> {
        let Lists {
            endpoints,
            config,
            collapsed,
            ..
        } = self.lists;
        let merged = merged_rule(config);
        let Some(index) = self.machine else {
            let machines = self.lists.machines();
            let machines = machines.filter(|machine| !merged.drops(machine.presence));
            let groups = |machine: Machine<'_>| collapsed.of(&endpoints[machine.index].endpoint_id);
            let units = machines.flat_map(|machine| units(machine, merged.order, groups(machine)));
            return sorted(units.collect(), merged, config, ListKey::Spaces);
        };
        // The spaces of a machine are in one list only.
        let own = |machine: &Machine<'_>| !self.lists.merged() || merged.drops(machine.presence);
        match self.lists.machine(index).filter(own) {
            Some(machine) => {
                sorted_machine(machine, config, collapsed.of(&endpoints[index].endpoint_id))
            }
            None => Sorted {
                units: Vec::new(),
                list: ListKey::SpacesOf(String::new()),
                moves: false,
            },
        }
    }
}

/// The list across machines sorts by the client's own `ui.workspace_sort`.
fn merged_rule(config: &ClientShellConfig) -> Rule {
    let priority = config.workspace_sort == crate::config::WorkspaceSortConfig::Priority;
    Rule {
        order: priority.then_some(config.workspace_order),
        across: true,
    }
}

/// The list of one machine sorts as its server says.
fn sorted_machine<'a>(
    machine: Machine<'a>,
    config: &ClientShellConfig,
    collapsed: Option<&HashSet<String>>,
) -> Sorted<'a> {
    let facts = machine.snapshot.resource_facts.as_ref();
    let sort = facts.and_then(|facts| facts.workspace_sort.as_deref());
    let rule = Rule {
        order: (sort == Some("priority")).then_some(config.workspace_order),
        across: false,
    };
    let units = units(machine, rule.order, collapsed);
    let list = ListKey::SpacesOf(machine.snapshot.boot_id.clone());
    sorted(units, rule, config, list)
}

fn sorted<'a>(
    mut units: Vec<Unit<'a>>,
    rule: Rule,
    config: &ClientShellConfig,
    list: ListKey,
) -> Sorted<'a> {
    if let Some(name) = config.spaces.zero.as_deref() {
        let mut held = units.iter().filter_map(|unit| unit.machine.held);
        let guest = held.all(|held| !config.superspaces.names_machines(held.superspace));
        choose_zero(&mut units, name, guest);
    }
    units.retain(|unit| unit.held || unit.facts.zero);
    for (own, unit) in units.iter_mut().enumerate() {
        unit.facts.own = own as u64;
    }
    super::sort(&mut units, &rule, |unit| &unit.facts);
    let moves = rule.order.is_some() && config.sort_motion.is_on();
    if moves {
        // Two links can lead to one server. A list in motion shows its rows once,
        // so number 0 has no second row either.
        let zero = units.iter().find(|unit| unit.facts.zero).map(Unit::key);
        units.retain(|unit| unit.facts.zero || Some(unit.key()) != zero);
    }
    Sorted { units, list, moves }
}

/// Number 0 is the space with this name that is pinned and not a child of a
/// group (fork issue 550). Across machines it is that of the first one that has
/// it. The others are pinned for their own lists, where they need the pin to be
/// number 0: here they are spaces without a pin (fork issue 605).
///
/// A chosen superspace has its own: the first one that it holds (fork issue 702).
/// Without any, one from elsewhere is there as a `guest`, or none.
fn choose_zero(units: &mut [Unit<'_>], name: &str, guest: bool) {
    let named = |unit: &Unit<'_>| {
        let own_pin = unit.own_pin()?;
        let workspace = &unit.machine.snapshot.workspaces[unit.entries[0].index];
        (workspace.label == name).then_some((unit.facts.machine, unit.facts.pin, own_pin))
    };
    let own = units.iter().filter(|unit| unit.held);
    let own = own.filter_map(named).min();
    let any = || units.iter().filter_map(named).min();
    let Some(zero) = own.or_else(|| guest.then(any).flatten()) else {
        return;
    };
    for unit in units {
        match named(unit) {
            Some(found) if found == zero => unit.facts.zero = true,
            Some((machine, ..)) if machine != zero.0 => unit.facts.pin = None,
            _ => {}
        }
    }
}

impl Unit<'_> {
    fn key(&self) -> RowKey {
        (self.machine.snapshot.boot_id.clone(), self.key.clone())
    }

    /// The pin of the top-level space, which the group can have from a child.
    fn own_pin(&self) -> Option<u64> {
        let workspace = &self.machine.snapshot.workspaces[self.entries[0].index];
        super::super::pins::workspace_pin(self.machine.snapshot, &workspace.workspace_id)
    }
}

fn in_drawn_order<'a>(sorted: Sorted<'a>, config: &ClientShellConfig) -> Vec<Unit<'a>> {
    let mut units = sorted.units;
    if sorted.moves || config.sort_motion.held(&sorted.list).is_some() {
        // Number 0 never moves: it is first at once.
        let zeros = units.partition_point(|unit| unit.facts.zero);
        let moving = units.split_off(zeros);
        let moving = config.sort_motion.project(&sorted.list, moving, Unit::key);
        units.extend(moving);
    }
    units
}

/// The rows of a sorted list in the order they are drawn now, with their numbers.
fn shown<'a>(sorted: Sorted<'a>, config: &ClientShellConfig) -> Vec<ListedSpace<'a>> {
    let mut units = in_drawn_order(sorted, config);
    mark_pins(&mut units);
    let mut numbers = 0..;
    let mut rows = Vec::new();
    for unit in units {
        for (row, mut entry) in unit.entries.into_iter().enumerate() {
            // Number 0 keeps it as a ghost: its key then says that the machine is not
            // ready.
            entry.visible_index = if unit.facts.zero && row == 0 {
                WorkspaceEntry::ZERO
            } else if unit.machine.presence.is_away() {
                WorkspaceEntry::UNNUMBERED
            } else {
                numbers.next().unwrap_or(WorkspaceEntry::UNNUMBERED)
            };
            rows.push(ListedSpace {
                machine: unit.machine,
                entry,
            });
        }
    }
    rows
}

/// Gives each pinned entry its rank among the pins of its machine, number 0
/// first, so that the colours of the marks run down the list without a gap.
fn mark_pins(units: &mut [Unit<'_>]) {
    let mut ranked = HashMap::<usize, Vec<u64>>::new();
    for unit in units.iter() {
        let facts = unit.machine.snapshot.resource_facts.as_ref();
        let Some(all) = facts.and_then(|facts| facts.workspace_pins.as_ref()) else {
            continue;
        };
        let pins = ranked.entry(unit.facts.machine).or_insert_with(|| {
            let mut pins = all.values().copied().collect::<Vec<_>>();
            pins.sort_unstable();
            pins.dedup();
            pins
        });
        let Some(own) = unit.own_pin() else {
            continue;
        };
        if unit.facts.zero || unit.facts.pin.is_none() {
            pins.retain(|pin| *pin != own);
        }
        if unit.facts.zero {
            pins.insert(0, own);
        }
    }
    for unit in units {
        let Some(pins) = ranked.get(&unit.facts.machine) else {
            continue;
        };
        let snapshot = unit.machine.snapshot;
        for entry in &mut unit.entries {
            let id = &snapshot.workspaces[entry.index].workspace_id;
            entry.pin_rank = super::super::pins::workspace_pin(snapshot, id)
                .and_then(|pin| pins.iter().position(|other| *other == pin));
        }
    }
}

/// The spaces of one machine in their own order. A worktree group is a main
/// checkout with its linked ones under it; a collapsed one shows only the linked
/// one that has the focus.
fn units<'a>(
    machine: Machine<'a>,
    order: Option<StatusOrder>,
    collapsed: Option<&HashSet<String>>,
) -> Vec<Unit<'a>> {
    let snapshot = machine.snapshot;
    let grouped = super::super::render::sidebar::grouped_worktree_keys(snapshot);
    let mut groups = HashMap::<&str, Vec<usize>>::new();
    for (index, workspace) in snapshot.workspaces.iter().enumerate() {
        if let Some(group) = group_of(workspace, &grouped) {
            groups.entry(group).or_default().push(index);
        }
    }
    let best = BestAgents::of(machine, order);
    let entry = |index: usize, group_collapsed: Option<bool>| WorkspaceEntry {
        pin_rank: None,
        visible_index: WorkspaceEntry::UNNUMBERED,
        group_collapsed,
        index,
        indented: group_collapsed.is_none(),
        last_child: false,
    };
    let mut units = Vec::<Unit<'a>>::new();
    for (index, workspace) in snapshot.workspaces.iter().enumerate() {
        let Some(group) = group_of(workspace, &grouped) else {
            units.push(Unit {
                machine,
                held: machine.holds_space(workspace),
                facts: best.facts(&[index]),
                key: format!("ws:{}", workspace.workspace_id),
                entries: vec![WorkspaceEntry {
                    indented: false,
                    ..entry(index, None)
                }],
            });
            continue;
        };
        let Some(members) = groups.remove(group) else {
            continue;
        };
        let closed = collapsed.is_some_and(|collapsed| collapsed.contains(group));
        let linked = |index: &usize| {
            let worktree = snapshot.workspaces[*index].worktree.as_ref();
            worktree.is_some_and(|worktree| worktree.is_linked_worktree)
        };
        let (mut children, mains): (Vec<_>, Vec<_>) = members.iter().copied().partition(linked);
        // The main checkout stays as the head of the ones that are held.
        let holds = |index: &usize| machine.holds_space(&snapshot.workspaces[*index]);
        let held = members.iter().any(holds);
        children.retain(holds);
        if closed {
            let focused = children
                .into_iter()
                .find(|child| snapshot.workspaces[*child].focused);
            children = focused.into_iter().collect();
        }
        for (at, main) in mains.into_iter().enumerate() {
            units.push(Unit {
                machine,
                held,
                facts: best.facts(&members),
                key: if at == 0 {
                    format!("space:{group}")
                } else {
                    format!("ws:{}", snapshot.workspaces[main].workspace_id)
                },
                entries: vec![entry(main, Some(closed))],
            });
        }
        // The children stand under the last main checkout; there is hardly ever
        // more than one.
        if let Some(unit) = units.last_mut() {
            unit.entries
                .extend(children.into_iter().map(|child| entry(child, None)));
            if let Some(last) = unit.entries[1..].last_mut() {
                last.last_child = true;
            }
        }
    }
    units
}

/// The worktree group a space belongs to.
fn group_of<'a>(workspace: &'a ClientShellWorkspace, grouped: &HashSet<&str>) -> Option<&'a str> {
    let worktree = workspace.worktree.as_ref()?;
    grouped
        .contains(worktree.key.as_str())
        .then_some(worktree.key.as_str())
}

/// The agent that places each space of a machine best.
struct BestAgents<'a> {
    machine: Machine<'a>,
    order: StatusOrder,
    agents: HashMap<&'a str, Facts>,
}

impl<'a> BestAgents<'a> {
    /// Without an `order` no agent places a space, so none is read.
    fn of(machine: Machine<'a>, order: Option<StatusOrder>) -> Self {
        let mut best = Self {
            machine,
            order: order.unwrap_or_default(),
            agents: HashMap::new(),
        };
        let agents = order.map_or(&[][..], |_| &machine.snapshot.agents);
        for agent in agents {
            let facts = Facts::of_agent(machine, agent, 0);
            let facts = match best.agents.get(agent.workspace_id.as_str()) {
                Some(other) => best.better(*other, facts),
                None => facts,
            };
            best.agents.insert(&agent.workspace_id, facts);
        }
        best
    }

    fn better(&self, one: Facts, other: Facts) -> Facts {
        let slot = |facts: &Facts| {
            super::super::state_presentation::row_rank(&self.order, facts.status, facts.background)
        };
        let best = if slot(&other) < slot(&one) {
            other
        } else {
            one
        };
        Facts {
            // The latest change of any of the agents, not only of the best one.
            changed: one.changed.max(other.changed),
            ..best
        }
    }

    /// The facts of the spaces `members`, which stand in the list as one.
    fn facts(&self, members: &[usize]) -> Facts {
        let snapshot = self.machine.snapshot;
        let of_space = |index: &usize| {
            let workspace = &snapshot.workspaces[*index];
            let id = workspace.workspace_id.as_str();
            let agent = self.agents.get(id).copied().unwrap_or(Facts {
                zero: false,
                pin: None,
                status: workspace.agent_status,
                background: Background::default(),
                changed: Changed::NEVER,
                machine: self.machine.index,
                presence: self.machine.presence,
                folded: None,
                own: 0,
            });
            Facts {
                pin: super::super::pins::workspace_pin(snapshot, id),
                ..agent
            }
        };
        let facts = members.iter().map(of_space).reduce(|one, other| Facts {
            pin: one.pin.into_iter().chain(other.pin).min(),
            ..self.better(one, other)
        });
        facts.unwrap_or_else(|| of_space(&members[0]))
    }
}
