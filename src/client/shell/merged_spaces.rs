//! The merged spaces list: with `ui.spaces_grouping = "merged"` and more than one
//! machine, the spaces of every online machine form one list (fork issue 420).
//!
//! This is the only place that list is built. Drawing, jump numbers, the
//! navigation keys and the mobile switcher all call [`merged_space_rows`], as the
//! agent panel's surfaces share `aggregate_navigation::aggregate_agent_rows`, so
//! what is drawn and what a key reaches cannot drift apart.
//!
//! The list is client presentation only. It reads the cached snapshots, takes no
//! lock and does no I/O.

use super::aggregate_navigation::{cached_snapshot, CachedEndpointSnapshot};
use super::*;

/// Where each machine's collapsed worktree groups live.
#[derive(Clone, Copy)]
pub(super) struct CollapsedGroups<'a> {
    pub(super) local: &'a HashSet<String>,
    pub(super) remote: &'a HashMap<ClientEndpointId, HashSet<String>>,
    /// The mobile switcher shows every group open.
    pub(super) ignore: bool,
}

impl<'a> CollapsedGroups<'a> {
    fn of(&self, endpoint_id: &ClientEndpointId) -> Option<&'a HashSet<String>> {
        if self.ignore {
            None
        } else if endpoint_id.is_local() {
            Some(self.local)
        } else {
            self.remote.get(endpoint_id)
        }
    }
}

/// One drawn space of an online machine. `entry.visible_index` is its jump index
/// in the one sequence across machines.
pub(super) struct MergedSpaceRow<'a> {
    pub(super) endpoint: CachedEndpointSnapshot<'a>,
    pub(super) entry: WorkspaceEntry,
}

impl<'a> MergedSpaceRow<'a> {
    pub(super) fn workspace(&self) -> &'a ClientShellWorkspace {
        &self.endpoint.snapshot.workspaces[self.entry.index]
    }
}

/// A machine that is not online, with its cached spaces in its own order. The
/// rows are dim and have no jump number.
pub(super) struct OfflineSpaces<'a> {
    pub(super) endpoint_index: usize,
    pub(super) endpoint: &'a ClientShellEndpoint,
    pub(super) entries: Vec<WorkspaceEntry>,
}

pub(super) struct MergedSpaces<'a> {
    /// The online rows, in drawn order.
    pub(super) rows: Vec<MergedSpaceRow<'a>>,
    /// One block per machine that is not online, in machine order, after every
    /// online row.
    pub(super) offline: Vec<OfflineSpaces<'a>>,
    /// The motion key of each unit in sorted order, for the motion's target. The
    /// zero space, put first in `rows` after the motion, keeps its sorted place here.
    pub(super) units: Vec<(String, String)>,
}

impl MergedSpaces<'_> {
    /// Every space on every machine that has a snapshot, for the header count.
    pub(super) fn total(endpoints: &[ClientShellEndpoint]) -> usize {
        endpoints
            .iter()
            .filter_map(|endpoint| endpoint.snapshot.as_deref())
            .map(|snapshot| snapshot.workspaces.len())
            .sum()
    }
}

/// The (endpoint, workspace) a jump index or a key reaches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MergedSpaceTarget {
    /// The `visible_index` of the row, which its jump key carries.
    pub(super) number: usize,
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) workspace_id: String,
}

/// A top-level space with the indented spaces that follow it, which sorts and
/// moves as one.
struct Unit<'a> {
    endpoint: CachedEndpointSnapshot<'a>,
    key: (String, String),
    entries: Vec<WorkspaceEntry>,
    /// Position among its machine's units, in the machine's own order.
    position: usize,
    /// (pin, slot of the best agent, recency of the latest change).
    rank: (Option<u64>, u8, u64),
}

fn online(endpoint: &ClientShellEndpoint) -> bool {
    endpoint.status == ClientEndpointStatus::Online && endpoint.snapshot.is_some()
}

/// The zero space of the first machine that has one is the zero space of the
/// list. That of another machine is pinned for its own list, where it needs the
/// pin to be number 0: here it is a space without a pin (fork issue 605).
fn unpin_other_zero_spaces(units: &mut [Unit<'_>], name: &str) {
    let zeros = units
        .iter()
        .enumerate()
        .filter(|(_, unit)| super::pins::is_zero(unit.endpoint.snapshot, name, &unit.entries[0]))
        .map(|(at, unit)| (at, unit.endpoint.endpoint_index))
        .collect::<Vec<_>>();
    let Some(&(_, first)) = zeros.first() else {
        return;
    };
    for (at, machine) in zeros {
        if machine == first {
            continue;
        }
        units[at].rank.0 = None;
        let removed = units[at].entries[0].pin_rank.take();
        // The colours of the machine's other pin marks run on without a gap.
        for rank in units
            .iter_mut()
            .filter(|unit| unit.endpoint.endpoint_index == machine)
            .flat_map(|unit| &mut unit.entries)
            .filter_map(|entry| entry.pin_rank.as_mut())
        {
            *rank -= usize::from(removed.is_some_and(|removed| *rank > removed));
        }
    }
}

/// The merged list. `project` applies the bubble-motion projection; pass false
/// only for the sorted target itself.
pub(super) fn merged_space_rows<'a>(
    endpoints: &'a [ClientShellEndpoint],
    config: &ClientShellConfig,
    collapsed: CollapsedGroups<'_>,
    project: bool,
) -> MergedSpaces<'a> {
    let empty = HashSet::new();
    let priority = config.workspace_sort == crate::config::WorkspaceSortConfig::Priority;
    let mut units: Vec<Unit<'a>> = Vec::new();
    for (endpoint_index, endpoint) in endpoints.iter().enumerate() {
        if !online(endpoint) {
            continue;
        }
        let Some(cached) = cached_snapshot(endpoint_index, endpoint) else {
            continue;
        };
        let snapshot = cached.snapshot;
        let groups = collapsed.of(&endpoint.endpoint_id).unwrap_or(&empty);
        let grouped = super::sidebar::grouped_worktree_keys(snapshot);
        let ranks = super::pins::WorkspaceRanks::new(
            snapshot,
            &grouped,
            config.sort_motion.workspace_order,
            |agent| {
                endpoint
                    .agent_recency
                    .get(&agent.pane_id)
                    .copied()
                    .unwrap_or_default()
            },
        );
        let mut entries = super::sidebar::workspace_tree_entries(snapshot, groups);
        super::sidebar::number_workspace_entries(snapshot, groups, &mut entries);
        super::pins::assign_pin_ranks(snapshot, &mut entries);
        let mut position = 0;
        for entry in entries {
            let workspace = &snapshot.workspaces[entry.index];
            if entry.indented {
                if let Some(unit) = units
                    .last_mut()
                    .filter(|unit: &&mut Unit<'_>| unit.endpoint.endpoint_index == endpoint_index)
                {
                    unit.entries.push(entry);
                    continue;
                }
            }
            let key = match workspace
                .worktree
                .as_ref()
                .filter(|worktree| grouped.contains(worktree.key.as_str()))
            {
                Some(worktree) => format!("space:{}", worktree.key),
                None => format!("ws:{}", workspace.workspace_id),
            };
            units.push(Unit {
                endpoint: cached,
                key: (snapshot.boot_id.clone(), key),
                entries: vec![entry],
                position,
                rank: ranks.of(workspace),
            });
            position += 1;
        }
    }

    if let Some(name) = config.sort_motion.zero_space.as_deref() {
        unpin_other_zero_spaces(&mut units, name);
    }

    // Pinned units first, by machine and then by pin order (a pin is a
    // per-server counter, so two machines' pins cannot be compared). Then the
    // rest under the client's own sort. The sort is stable.
    units.sort_by_key(|unit| match unit.rank.0 {
        Some(pin) => (
            false,
            unit.endpoint.endpoint_index as u64,
            pin,
            std::cmp::Reverse(0),
            0,
            0,
        ),
        None if priority => (
            true,
            u64::from(unit.rank.1),
            0,
            std::cmp::Reverse(unit.rank.2),
            unit.endpoint.endpoint_index,
            unit.position,
        ),
        None => (
            true,
            unit.endpoint.endpoint_index as u64,
            0,
            std::cmp::Reverse(0),
            0,
            unit.position,
        ),
    });
    if project && priority {
        let target = units
            .iter()
            .map(|unit| unit.key.clone())
            .collect::<Vec<_>>();
        let order = config.sort_motion.project_merged(&target);
        if order != target {
            let mut slots = units.into_iter().map(Some).collect::<Vec<_>>();
            units = order
                .iter()
                .filter_map(|key| {
                    let at = target.iter().position(|other| other == key)?;
                    slots[at].take()
                })
                .collect();
        }
    }

    let keys = units.iter().map(|unit| unit.key.clone()).collect();
    // After the motion, like the list of one machine. With the name pinned on
    // two machines, the one that kept its pin above is drawn first and is it.
    let zero = config.sort_motion.zero_space.as_deref().and_then(|name| {
        units.iter().position(|unit| {
            unit.rank.0.is_some()
                && super::pins::is_zero(unit.endpoint.snapshot, name, &unit.entries[0])
        })
    });
    if let Some(at) = zero {
        units[..=at].rotate_right(1);
        let machine = units[0].endpoint.endpoint_index;
        super::pins::first_pin(
            units
                .iter_mut()
                .filter(|unit| unit.endpoint.endpoint_index == machine)
                .flat_map(|unit| &mut unit.entries),
        );
    }

    let mut rows = Vec::new();
    for unit in units {
        for mut entry in unit.entries {
            entry.visible_index = match (zero, rows.len()) {
                (Some(_), 0) => WorkspaceEntry::ZERO,
                (Some(_), row) => row - 1,
                (None, row) => row,
            };
            rows.push(MergedSpaceRow {
                endpoint: unit.endpoint,
                entry,
            });
        }
    }

    let offline = endpoints
        .iter()
        .enumerate()
        .filter(|(_, endpoint)| !online(endpoint))
        .map(|(endpoint_index, endpoint)| OfflineSpaces {
            endpoint_index,
            endpoint,
            entries: endpoint
                .snapshot
                .as_deref()
                .map(|snapshot| {
                    super::sidebar::workspace_entries(
                        snapshot,
                        collapsed.of(&endpoint.endpoint_id).unwrap_or(&empty),
                        project.then_some(&config.sort_motion),
                    )
                    .into_iter()
                    .map(|mut entry| {
                        entry.visible_index = WorkspaceEntry::UNNUMBERED;
                        entry
                    })
                    .collect()
                })
                .unwrap_or_default(),
        })
        .collect();
    MergedSpaces {
        rows,
        offline,
        units: keys,
    }
}

impl ClientShellState {
    /// Whether the spaces are one list across machines.
    pub(super) fn merged_spaces_active(&self) -> bool {
        self.multi_endpoint_active()
            && self.config.spaces_grouping == crate::config::SpacesGroupingConfig::Merged
    }

    /// The merged list as drawn now. `ignore_collapsed` shows every worktree
    /// group open, as the phone layout does.
    pub(super) fn merged_spaces(&self, ignore_collapsed: bool) -> MergedSpaces<'_> {
        merged_space_rows(
            &self.endpoints,
            &self.config,
            CollapsedGroups {
                local: &self.collapsed_groups,
                remote: &self.remote_collapsed_groups,
                ignore: ignore_collapsed,
            },
            true,
        )
    }

    /// The (endpoint, workspace) of each online row, in drawn order, which is
    /// the order the jump numbers and the keys walk.
    pub(super) fn merged_space_targets(&self, ignore_collapsed: bool) -> Vec<MergedSpaceTarget> {
        self.merged_spaces(ignore_collapsed)
            .rows
            .iter()
            .map(|row| MergedSpaceTarget {
                number: row.entry.visible_index,
                endpoint_id: row.endpoint.endpoint_id.clone(),
                workspace_id: row.workspace().workspace_id.clone(),
            })
            .collect()
    }
}
