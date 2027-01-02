//! Bubble motion for the lists that sort by state (`ui.sort_motion*`).
//!
//! Fork-only cosmetic: a re-sorted row holds its place for the settle delay,
//! then travels one slot per step instead of teleporting. Motion is client
//! state, with one engine per list that shows. The engines advance only in
//! [`ClientShellState::tick_sort_motion`]; every reader goes through the pure
//! [`SortMotion::project`], so all agree on one order between ticks. A tick
//! never touches the endpoint: it only asks the client to recompose its chrome.
//!
//! While the prefix is down every list keeps the rows it had, in motion or not:
//! the next key can be a number that the user has just read (fork issue 672).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::client::shell::list_motion::{ListMotion, ListMotionEasing, ListMotionTiming};
use crate::client::shell::{ClientShellMode, ClientShellState};
use crate::config::Config;

/// One list on the screen.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::client::shell) enum ListKey {
    Agents,
    /// The spaces of all machines in one list.
    Spaces,
    /// The spaces of the server with this boot id.
    SpacesOf(String),
}

/// A row that moves: a boot id with an agent or a space of that server. A
/// worktree group moves as one.
pub(super) type RowKey = (String, String);

/// The rows of a list in sorted order.
pub(super) type Target = (ListKey, Vec<RowKey>);

/// Where a row was drawn when the prefix went down.
#[derive(Debug, Default)]
pub(super) struct Spot {
    /// More than one when two links lead to its server and it shows twice.
    at: Vec<usize>,
    /// Under the line of the idle agents.
    pub(super) idle: bool,
}

/// The rows of a list as they are drawn, each with whether it is under the line.
pub(super) fn spots(rows: impl Iterator<Item = (RowKey, bool)>) -> HashMap<RowKey, Spot> {
    let mut spots = HashMap::<RowKey, Spot>::new();
    for (at, (key, idle)) in rows.enumerate() {
        let spot = spots.entry(key).or_default();
        spot.at.push(at);
        spot.idle = idle;
    }
    spots
}

#[derive(Debug, Default)]
pub(crate) struct SortMotion {
    /// `None` when `ui.sort_motion = "instant"`: lists re-sort at once.
    timing: Option<ListMotionTiming>,
    pub(super) engines: HashMap<ListKey, ListMotion<RowKey>>,
    /// The rows of each list while the prefix is down, and until the next frame.
    held: HashMap<ListKey, HashMap<RowKey, Spot>>,
    /// When the next step is due, for the client timer.
    pub(in crate::client::shell) deadline: Option<Instant>,
}

fn timing_from_config(config: &Config) -> Option<ListMotionTiming> {
    (config.ui.sort_motion == crate::config::SortMotionConfig::Bubble).then(|| ListMotionTiming {
        settle: Duration::from_millis(config.ui.sort_motion_settle_ms),
        step: Duration::from_millis(config.ui.sort_motion_step_ms.max(1)),
        easing: match config.ui.sort_motion_easing {
            crate::config::SortMotionEasingConfig::Linear => ListMotionEasing::Linear,
            crate::config::SortMotionEasingConfig::Bubble => ListMotionEasing::Bubble,
        },
    })
}

impl SortMotion {
    pub(in crate::client::shell) fn from_config(config: &Config) -> Self {
        Self {
            timing: timing_from_config(config),
            ..Self::default()
        }
    }

    /// Switching to `instant` drops every engine, so the lists snap to their
    /// sorted order; a timing change keeps rows already in flight.
    pub(in crate::client::shell) fn apply_live_config(&mut self, config: &Config) {
        match timing_from_config(config) {
            Some(timing) => self.timing = Some(timing),
            None => *self = Self::default(),
        }
    }

    /// Shows every list in its sorted order now.
    pub(in crate::client::shell) fn restart(&mut self) {
        self.engines.clear();
        self.deadline = None;
    }

    pub(super) fn is_on(&self) -> bool {
        self.timing.is_some()
    }

    /// The rows that `list` holds under the prefix.
    pub(super) fn held(&self, list: &ListKey) -> Option<&HashMap<RowKey, Spot>> {
        self.held.get(list)
    }

    /// The sorted `rows` of a list in the order they are drawn now.
    pub(super) fn project<T>(
        &self,
        list: &ListKey,
        rows: Vec<T>,
        key: impl Fn(&T) -> RowKey,
    ) -> Vec<T> {
        if let Some(held) = self.held(list) {
            let mut seen = HashMap::<RowKey, usize>::new();
            let mut placed = Vec::with_capacity(rows.len());
            for row in rows {
                let key = key(&row);
                // A row that came meanwhile is last, so that it moves no number.
                let mut at = Some(usize::MAX);
                if let Some(spot) = held.get(&key) {
                    // One more of a row that shows already has no place.
                    let times = seen.entry(key).or_default();
                    at = spot.at.get(*times).copied();
                    *times += 1;
                }
                placed.extend(at.map(|at| (at, row)));
            }
            placed.sort_by_key(|(at, _)| *at);
            return placed.into_iter().map(|(_, row)| row).collect();
        }
        let still = ListMotion::default();
        let engine = self.engines.get(list).unwrap_or(&still);
        let target = rows.iter().map(key).collect::<Vec<_>>();
        let order = engine.project(&target);
        if order == target {
            return rows;
        }
        let mut rows = rows.into_iter().map(Some).collect::<Vec<_>>();
        order
            .iter()
            .filter_map(|key| {
                let position = target.iter().position(|other| other == key)?;
                rows[position].take()
            })
            .collect()
    }

    /// Moves every list one step toward its target. A list that is not in
    /// `targets` does not show in motion, and loses its engine.
    fn advance(&mut self, now: Instant, timing: ListMotionTiming, targets: &[Target]) -> bool {
        self.engines
            .retain(|list, _| targets.iter().any(|(target, _)| target == list));
        self.deadline = None;
        let mut changed = false;
        for (list, target) in targets {
            let engine = self.engines.entry(list.clone()).or_default();
            let before = engine.project(target);
            changed |= engine.tick(now, target, timing) != before.as_slice();
            self.deadline = [self.deadline, engine.next_due(timing)]
                .into_iter()
                .flatten()
                .min();
        }
        changed
    }
}

impl ClientShellState {
    /// The prefix goes down: the lists keep the rows that are on the screen.
    pub(in crate::client::shell) fn start_prefix(&mut self) {
        self.mode = ClientShellMode::Prefix;
        let lists = self.lists();
        let mut held = lists.drawn_spaces();
        held.insert(ListKey::Agents, lists.drawn_agents());
        self.config.sort_motion.held = held;
    }

    #[cfg(test)]
    pub(in crate::client::shell) fn holds_rows(&self) -> bool {
        !self.config.sort_motion.held.is_empty()
    }

    /// Lets the rows go once the prefix is up. Not by the key itself: its number
    /// is for the rows that were held. Returns whether there were any.
    pub(in crate::client::shell) fn release_rows(&mut self) -> bool {
        let held = &mut self.config.sort_motion.held;
        let release = self.mode != ClientShellMode::Prefix && !held.is_empty();
        if release {
            held.clear();
        }
        release
    }

    /// Advances the lists of the sidebar toward their sorted order. Returns true
    /// when a displayed order moved and the chrome needs recomposing. The client
    /// loop calls this on each timer wake, so a new sort order starts its settle
    /// delay within one wake; the only mutation point for motion.
    pub(crate) fn tick_sort_motion(&mut self, now: Instant) -> bool {
        let released = self.release_rows();
        if !self.config.sort_motion.held.is_empty() {
            self.config.sort_motion.deadline = None;
            return false;
        }
        let Some(timing) = self.config.sort_motion.timing else {
            return released;
        };
        let lists = self.lists();
        let mut targets = lists.spaces_targets();
        targets.extend(lists.agents_target());
        self.config.sort_motion.advance(now, timing, &targets) | released
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::*;
    use super::*;
    use crate::api::schema::AgentStatus;

    const SETTLE: Duration = Duration::from_millis(2000);
    const STEP: Duration = Duration::from_millis(150);

    /// ws_1, then "a", then the worktree group "repo" (parent + child), all
    /// idle, under the endpoint's priority space sort.
    fn spaces() -> ClientShellSnapshot {
        let mut snapshot = super::super::super::tests::snapshot();
        let mut a = snapshot.workspaces[0].clone();
        a.workspace_id = "a".into();
        let mut parent = a.clone();
        parent.workspace_id = "parent".into();
        parent.worktree = Some(crate::protocol::ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: false,
        });
        let mut child = parent.clone();
        child.workspace_id = "child".into();
        child.worktree.as_mut().unwrap().is_linked_worktree = true;
        snapshot.workspaces.extend([a, parent, child]);
        for workspace in &mut snapshot.workspaces {
            workspace.agent_status = AgentStatus::Idle;
        }
        snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
            workspace_sort: Some("priority".into()),
            ..Default::default()
        });
        snapshot
    }

    fn with_status(
        mut snapshot: ClientShellSnapshot,
        id: &str,
        status: AgentStatus,
    ) -> ClientShellSnapshot {
        snapshot.revision += 1;
        for workspace in &mut snapshot.workspaces {
            if workspace.workspace_id == id {
                workspace.agent_status = status;
            }
        }
        snapshot
    }

    fn drawn_spaces(state: &ClientShellState) -> Vec<String> {
        let snapshot = state.snapshot.as_deref().unwrap();
        state
            .navigation_workspace_entries(snapshot)
            .iter()
            .map(|entry| snapshot.workspaces[entry.index].workspace_id.clone())
            .collect()
    }

    fn agent(pane: &str, status: &str) -> crate::protocol::ClientShellAgent {
        serde_json::from_value(serde_json::json!({
            "pane_id":pane,"workspace_id":"ws_1","tab_id":"tab_1","name":null,"display_agent":null,"agent":null,"title":null,
            "terminal_title":null,"terminal_title_stripped":null,"agent_status":status,"state_change_seq":0,"state_labels":[],"tokens":[],"focused":false
        }))
        .unwrap()
    }

    fn drawn_agents(state: &ClientShellState) -> Vec<String> {
        let agents = state.lists().agents().rows.into_iter();
        agents.map(|row| row.agent.pane_id.clone()).collect()
    }

    #[test]
    fn a_resorted_space_holds_then_bubbles_one_unit_per_step_with_its_group_whole() {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(spaces()));
        let t0 = Instant::now();
        assert!(!state.tick_sort_motion(t0));
        assert_eq!(drawn_spaces(&state), ["ws_1", "a", "parent", "child"]);
        assert_eq!(state.config.sort_motion.deadline, None);

        // The linked worktree blocks: the whole group sorts to the top.
        state.set_snapshot(Box::new(with_status(
            spaces(),
            "child",
            AgentStatus::Blocked,
        )));
        assert_eq!(drawn_spaces(&state), ["ws_1", "a", "parent", "child"]);
        assert!(!state.tick_sort_motion(t0));
        assert_eq!(drawn_spaces(&state), ["ws_1", "a", "parent", "child"]);
        assert_eq!(state.config.sort_motion.deadline, Some(t0 + SETTLE));
        assert!(state.timer_delay(t0) <= Duration::from_millis(100));

        assert!(!state.tick_sort_motion(t0 + SETTLE / 2));
        assert!(state.tick_sort_motion(t0 + SETTLE));
        assert_eq!(drawn_spaces(&state), ["ws_1", "parent", "child", "a"]);
        assert_eq!(state.config.sort_motion.deadline, Some(t0 + SETTLE + STEP));
        assert!(!state.tick_sort_motion(t0 + SETTLE + STEP / 2));
        assert!(state.tick_sort_motion(t0 + SETTLE + STEP));
        assert_eq!(drawn_spaces(&state), ["parent", "child", "ws_1", "a"]);
        assert_eq!(state.config.sort_motion.deadline, None);
        let snapshot = state.snapshot.as_deref().unwrap();
        let entries = state.navigation_workspace_entries(snapshot);
        assert_eq!(
            entries.iter().map(|e| e.visible_index).collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
    }

    #[test]
    fn instant_motion_manual_sort_and_reload_to_instant_resort_at_once() {
        let mut config = Config::default();
        config.ui.sort_motion = crate::config::SortMotionConfig::Instant;
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
        state.set_snapshot(Box::new(spaces()));
        let t0 = Instant::now();
        assert!(!state.tick_sort_motion(t0));
        state.set_snapshot(Box::new(with_status(spaces(), "a", AgentStatus::Blocked)));
        assert!(!state.tick_sort_motion(t0));
        assert_eq!(drawn_spaces(&state)[0], "a");
        assert_eq!(state.config.sort_motion.deadline, None);

        // Manual space order never animates and drops its engine.
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        let mut manual = spaces();
        manual.resource_facts = None;
        state.set_snapshot(Box::new(manual.clone()));
        assert!(!state.tick_sort_motion(t0));
        assert!(state.config.sort_motion.engines.is_empty());

        // Bubble in flight, then a reload to instant snaps to the target.
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(spaces()));
        state.tick_sort_motion(t0);
        state.set_snapshot(Box::new(with_status(spaces(), "a", AgentStatus::Blocked)));
        state.tick_sort_motion(t0);
        assert_eq!(drawn_spaces(&state)[0], "ws_1");
        state.config.apply_live_config(&config, &[], &[]);
        assert_eq!(drawn_spaces(&state)[0], "a");
        assert_eq!(state.config.sort_motion.deadline, None);
        assert!(!state.tick_sort_motion(t0 + SETTLE));
    }

    #[test]
    fn agent_panel_jump_order_follows_the_drawn_motion_order() {
        let mut config = Config::default();
        config.ui.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
        let mut snapshot = super::super::super::tests::snapshot();
        snapshot.agents = vec![agent("pane_1", "idle"), agent("pane_2", "idle")];
        state.set_snapshot(Box::new(snapshot.clone()));
        let t0 = Instant::now();
        assert!(!state.tick_sort_motion(t0));
        assert_eq!(drawn_agents(&state), ["pane_1", "pane_2"]);

        snapshot.revision += 1;
        snapshot.agents[1] = agent("pane_2", "blocked");
        state.set_snapshot(Box::new(snapshot));
        assert!(!state.tick_sort_motion(t0));
        assert_eq!(drawn_agents(&state), ["pane_1", "pane_2"]);
        let rows = state.lists().agents().rows;
        assert_eq!(
            rows.iter()
                .map(|row| (row.agent.pane_id.as_str(), row.jump_index))
                .collect::<Vec<_>>(),
            [("pane_1", 0), ("pane_2", 1)]
        );
        assert!(state.tick_sort_motion(t0 + SETTLE));
        assert_eq!(drawn_agents(&state), ["pane_2", "pane_1"]);
        assert_eq!(state.config.sort_motion.deadline, None);

        // Leaving priority sort drops the engine and the panel follows its own order.
        state.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Spaces;
        assert!(!state.tick_sort_motion(t0 + SETTLE + STEP));
        assert!(state.config.sort_motion.engines.is_empty());
    }
}
