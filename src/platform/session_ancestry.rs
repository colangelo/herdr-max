//! The ancestry rule for a pane's session on Windows (fork issue 421).
//!
//! Windows keeps a process's parent pid after the parent exits, so a pid
//! that was reused can look like the parent of a process that is not its
//! child. A real child is always created after its parent, so an edge from a
//! listed parent to an entry counts only when the entry was created later.

use std::collections::{HashMap, HashSet, VecDeque};

/// The pids below `root_pid` joined by edges that hold, in breadth-first
/// order and without `root_pid` itself. `links` is `(pid, parent pid)` for
/// each snapshot entry; `created` reads a pid's creation time and is called
/// only for the two ends of an edge being tested. An edge whose creation
/// time on either end cannot be read is not followed.
pub(crate) fn session_descendants(
    root_pid: u32,
    links: &[(u32, u32)],
    created: impl Fn(u32) -> Option<u64>,
) -> Vec<u32> {
    let mut children_by_parent = HashMap::<u32, Vec<u32>>::new();
    for &(pid, parent_pid) in links {
        children_by_parent.entry(parent_pid).or_default().push(pid);
    }

    let mut output = Vec::new();
    let mut queue = VecDeque::from([root_pid]);
    let mut visited = HashSet::from([root_pid]);
    while let Some(parent) = queue.pop_front() {
        let Some(children) = children_by_parent.get(&parent) else {
            continue;
        };
        let Some(parent_created) = created(parent) else {
            continue;
        };
        for &child in children {
            if visited.contains(&child) {
                continue;
            }
            if created(child).is_some_and(|child_created| child_created > parent_created) {
                visited.insert(child);
                output.push(child);
                queue.push_back(child);
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::session_descendants;
    use std::collections::HashMap;

    fn listing(root: u32, entries: &[(u32, u32, Option<u64>)]) -> Vec<u32> {
        let links: Vec<(u32, u32)> = entries.iter().map(|&(p, pp, _)| (p, pp)).collect();
        let times: HashMap<u32, Option<u64>> = entries.iter().map(|&(p, _, c)| (p, c)).collect();
        let mut pids = session_descendants(root, &links, |pid| times.get(&pid).copied().flatten());
        pids.sort_unstable();
        pids
    }

    #[test]
    fn a_child_created_after_its_parent_is_listed() {
        let pids = listing(
            10,
            &[(10, 1, Some(100)), (20, 10, Some(200)), (30, 20, Some(300))],
        );
        assert_eq!(pids, vec![20, 30]);
    }

    #[test]
    fn a_stale_child_created_before_its_listed_parent_is_left_out_with_its_subtree() {
        // 20 names pid 10 as its parent but began before the shell: its real
        // parent was an earlier owner of the pid. 30 hangs below 20.
        let pids = listing(
            10,
            &[
                (10, 1, Some(500)),
                (20, 10, Some(100)),
                (30, 20, Some(600)),
                (40, 10, Some(700)),
            ],
        );
        assert_eq!(pids, vec![40]);
    }

    #[test]
    fn an_entry_whose_creation_time_cannot_be_read_is_left_out() {
        let pids = listing(
            10,
            &[(10, 1, Some(100)), (20, 10, None), (30, 10, Some(300))],
        );
        assert_eq!(pids, vec![30]);
        let pids = listing(10, &[(10, 1, None), (20, 10, Some(200))]);
        assert!(pids.is_empty());
    }

    #[test]
    fn pid_reuse_cycles_end() {
        let pids = listing(
            10,
            &[
                (10, 30, Some(100)),
                (20, 10, Some(200)),
                (30, 20, Some(300)),
            ],
        );
        assert_eq!(pids, vec![20, 30]);
    }
}
