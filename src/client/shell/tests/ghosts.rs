//! `ui.ghosts` (fork issue 630): the rows of a machine that is away.

use std::time::{Duration, Instant};

use super::background_order::machine;
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::client::shell::ghosts::{HOLD, LIT, SEARCH, SINK};
use crate::config::{
    AgentPanelSortConfig, BarStyleConfig, GhostsConfig, SortMotionConfig, SpacesGroupingConfig,
    WorkspaceSortConfig,
};
use crate::input::{KeybindAction, KeybindMatch};
use crate::protocol::{CellData, ClientAgentConversation, ClientAgentIdentity};

pub(super) const COLS: u16 = 110;
pub(super) const ROWS: u16 = 60;
pub(super) const LAB: [(&str, AgentStatus, u64); 4] = [
    ("asker", AgentStatus::Blocked, 1),
    ("builder", AgentStatus::Working, 2),
    ("waiter", AgentStatus::Working, 3),
    ("resting", AgentStatus::Idle, 4),
];

pub(super) fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

pub(super) fn config(grouping: SpacesGroupingConfig, sort: AgentPanelSortConfig) -> Config {
    let mut config = Config::default();
    config.ui.ghosts = GhostsConfig::Away;
    config.ui.spaces_grouping = grouping;
    config.ui.agent_panel_sort = sort;
    config.ui.sort_motion = SortMotionConfig::Instant;
    config.ui.show_agent_numbers = true;
    config.ui.show_workspace_numbers = true;
    config.ui.sidebar_width = 36;
    config
}

/// The snapshot of the machine that goes away. `waiter` waits for work it left
/// running.
pub(super) fn lab(boot: &str, agents: &[(&str, AgentStatus, u64)]) -> ClientShellSnapshot {
    let mut snapshot = machine(boot, agents, "waiter");
    let pane = snapshot.panes[0].clone();
    snapshot.panes = agents
        .iter()
        .map(|(name, _, _)| {
            let mut pane = pane.clone();
            pane.pane_id = (*name).into();
            pane.cwd = Some(format!("/work/{name}"));
            pane
        })
        .collect();
    snapshot
}

/// This machine, `Lab`, and `Studio` after it. `Lab` is the one that goes away.
pub(super) struct Window {
    pub(super) state: ClientShellState,
    pub(super) lab: ClientEndpointId,
    pub(super) now: Instant,
}

impl Window {
    pub(super) fn new(config: &Config) -> Self {
        let mut window = Self::start(ClientShellConfig::from_config(config));
        window.back(lab("boot-2", &LAB));
        window
    }

    /// A window that `Lab` has not answered yet.
    pub(super) fn start(config: ClientShellConfig) -> Self {
        let mut state = ClientShellState::new(config);
        let profile = |id: char, label: &str| SavedSshEndpoint {
            id: ProfileId::parse(id.to_string().repeat(32)).expect("id"),
            label: label.into(),
            target: format!("dev@{}.example", label.to_lowercase()),
            session: "agents".into(),
            enabled: true,
        };
        let profiles = [profile('a', "Lab"), profile('b', "Studio")];
        let ids = profiles
            .iter()
            .map(|profile| ClientEndpointId::Ssh(profile.id.clone()))
            .collect::<Vec<_>>();
        state.set_endpoint_catalog(&profiles);
        let here = [
            ("reviewer", AgentStatus::Idle, 1),
            ("writer", AgentStatus::Working, 2),
        ];
        state.set_snapshot(Box::new(machine("boot-1", &here, "")));
        state.set_pane_surface(surface());
        let far = [("painter", AgentStatus::Idle, 1)];
        state.set_endpoint_status(&ids[1], ClientEndpointStatus::Online);
        state.set_endpoint_snapshot(&ids[1], Box::new(machine("boot-3", &far, "")));
        Self {
            state,
            lab: ids[0].clone(),
            now: Instant::now(),
        }
    }

    pub(super) fn status(&mut self, status: ClientEndpointStatus) {
        self.state
            .set_endpoint_status_at(&self.lab, status, self.now);
    }

    pub(super) fn lose(&mut self) {
        self.status(ClientEndpointStatus::Reconnecting);
    }

    /// Lets time pass as the client loop does. Returns whether to draw again.
    pub(super) fn wait(&mut self, time: Duration) -> bool {
        self.now += time;
        self.state.tick_ghosts(self.now)
    }

    /// `Lab` is back and sends `snapshot`.
    pub(super) fn back(&mut self, snapshot: ClientShellSnapshot) {
        self.status(ClientEndpointStatus::Online);
        self.state
            .set_endpoint_snapshot(&self.lab, Box::new(snapshot));
        self.wait(secs(0));
    }

    pub(super) fn draw(&mut self) -> FrameData {
        self.state.compose(COLS, ROWS).expect("frame");
        self.state.compose(COLS, ROWS).expect("frame").frame
    }

    /// The drawn agents, first row first.
    pub(super) fn agents(&self) -> Vec<(Rect, String)> {
        let mut rows = self
            .state
            .hits
            .endpoint_agents
            .iter()
            .map(|(rect, _, pane)| (*rect, pane.clone()))
            .collect::<Vec<_>>();
        rows.sort_by_key(|(rect, _)| rect.y);
        rows
    }

    pub(super) fn agent_names(&mut self) -> Vec<String> {
        self.draw();
        self.agents().into_iter().map(|(_, name)| name).collect()
    }

    pub(super) fn agent(&self, name: &str) -> Rect {
        let rows = self.agents();
        let row = rows.iter().find(|(_, pane)| pane == name);
        row.unwrap_or_else(|| panic!("no row {name}")).0
    }

    pub(super) fn space(&self, name: &str) -> Rect {
        let id = format!("space_{name}");
        let hits = &self.state.hits.workspaces;
        let hit = hits.iter().find(|hit| hit.workspace_id == id);
        hit.unwrap_or_else(|| panic!("no space {name}")).rect
    }

    /// The names of the drawn spaces, first row first.
    pub(super) fn space_names(&mut self) -> Vec<String> {
        self.draw();
        let mut hits = self.state.hits.workspaces.iter().collect::<Vec<_>>();
        hits.sort_by_key(|hit| hit.rect.y);
        hits.iter()
            .map(|hit| hit.workspace_id.trim_start_matches("space_").to_owned())
            .collect()
    }

    /// The row of the machine that goes away.
    pub(super) fn machine_row(&mut self) -> Option<String> {
        let frame = self.draw();
        let hits = &self.state.hits.machines;
        let hit = hits.iter().find(|hit| hit.endpoint_id == self.lab)?;
        Some(text(&frame, hit.rect))
    }
}

fn cells(frame: &FrameData, rect: Rect) -> Vec<&CellData> {
    (rect.y..rect.bottom())
        .flat_map(|y| (rect.x..rect.right()).map(move |x| (x, y)))
        .map(|(x, y)| &frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)])
        .collect()
}

pub(super) fn text(frame: &FrameData, rect: Rect) -> String {
    let cells = cells(frame, rect);
    let rows = cells.chunks(usize::from(rect.width).max(1));
    rows.map(|row| {
        let row: String = row.iter().map(|cell| cell.symbol.as_str()).collect();
        row.trim_end().to_owned()
    })
    .collect::<Vec<_>>()
    .join("\n")
}

pub(super) fn dim(frame: &FrameData, rect: Rect) -> bool {
    let bit = Modifier::DIM.bits();
    let mut written = cells(frame, rect)
        .into_iter()
        .filter(|cell| cell.symbol != " ");
    written.all(|cell| cell.modifier & bit != 0)
}

/// Whether some cell of `rect` has the lit mark.
pub(super) fn lit(window: &Window, frame: &FrameData, rect: Rect) -> bool {
    let accent = crate::protocol::color_to_u32(window.state.config.palette.accent);
    cells(frame, rect).iter().any(|cell| cell.bg == accent)
}

pub(super) const PER_HOST: SpacesGroupingConfig = SpacesGroupingConfig::PerHost;
pub(super) const MERGED: SpacesGroupingConfig = SpacesGroupingConfig::Merged;
pub(super) const SPACES: AgentPanelSortConfig = AgentPanelSortConfig::Spaces;
pub(super) const PRIORITY: AgentPanelSortConfig = AgentPanelSortConfig::Priority;

/// Every look of the sidebar: grouping, sort, collapsed.
fn looks() -> Vec<(Config, bool)> {
    let mut looks = Vec::new();
    for grouping in [PER_HOST, MERGED] {
        for sort in [SPACES, PRIORITY] {
            for collapsed in [false, true] {
                let mut config = config(grouping, sort);
                if sort == PRIORITY {
                    config.ui.workspace_sort = WorkspaceSortConfig::Priority;
                    config.ui.bar_style = BarStyleConfig::Color;
                }
                config.ui.agent_panel_fold_idle = collapsed;
                looks.push((config, collapsed));
            }
        }
    }
    looks
}

fn window_of((config, collapsed): &(Config, bool)) -> Window {
    let mut window = Window::new(config);
    window.state.sidebar_collapsed = *collapsed;
    window
}

#[test]
fn a_short_loss_changes_nothing_on_screen() {
    for look in looks() {
        let mut window = window_of(&look);
        let before = window.draw();
        assert_eq!(window.state.ghost_deadline, None);
        window.lose();
        assert!(window.draw() == before, "at the loss: {look:?}");
        // The attempts to connect again report what they find.
        window.wait(secs(3));
        window.status(ClientEndpointStatus::Attention);
        let id = window.lab.clone();
        window
            .state
            .set_machine_diagnostic(&id, "Permission denied (publickey).".into());
        assert!(!window.wait(HOLD - secs(3) - Duration::from_millis(1)));
        assert!(window.draw() == before, "9.9 s: {look:?}");

        window.back(lab("boot-2", &LAB));
        assert!(window.draw() == before, "back: {look:?}");
        assert_eq!(window.state.ghost_deadline, None);
        assert!(!window.wait(secs(600)));
        assert!(window.draw() == before, "later: {look:?}");
    }
}

#[test]
fn with_the_setting_off_a_loss_looks_as_it_always_did() {
    assert_eq!(Config::default().ui.ghosts, GhostsConfig::Off);
    for mut look in looks() {
        look.0.ui.ghosts = GhostsConfig::Off;
        let mut window = window_of(&look);
        let online = window.draw();
        window.lose();
        let lost = window.draw();
        assert!(lost != online);
        for time in [HOLD, SINK, secs(3600)] {
            assert!(!window.wait(time));
            assert!(window.draw() == lost, "{time:?}");
        }

        // On by a reload, the time already away counts; off again, it is gone.
        look.0.ui.ghosts = GhostsConfig::Away;
        window.state.config.apply_live_config(&look.0, &[], &[]);
        window.state.refresh_ghosts(window.now);
        assert!(window.draw() != lost);
        assert!(window.state.ghost_deadline.is_some());
        look.0.ui.ghosts = GhostsConfig::Off;
        window.state.config.apply_live_config(&look.0, &[], &[]);
        window.state.refresh_ghosts(window.now);
        assert!(window.draw() == lost);
        assert_eq!(window.state.ghost_deadline, None);

        // The return is today's too.
        window.back(lab("boot-2", &LAB));
        assert!(window.draw() == online);
        assert_eq!(window.state.ghost_deadline, None);
    }
}

#[test]
fn a_ghost_stays_in_its_place_dim_and_marked() {
    let order = [
        "reviewer", "writer", "asker", "builder", "waiter", "resting", "painter",
    ];
    for grouping in [PER_HOST, MERGED] {
        let mut window = Window::new(&config(grouping, SPACES));
        assert_eq!(window.agent_names(), order);
        let spaces = window.space_names();
        window.lose();
        assert!(window.wait(HOLD));
        assert_eq!(window.agent_names(), order);
        assert_eq!(window.space_names(), spaces);
        let frame = window.draw();
        for name in ["asker", "builder", "waiter", "resting"] {
            let row = text(&frame, window.agent(name));
            assert!(row.ends_with(" away"), "{row}");
            assert!(dim(&frame, window.agent(name)), "{row}");
            assert!(dim(&frame, window.space(name)), "{name}");
        }
        assert!(!dim(&frame, window.agent("painter")));
        assert_eq!(
            window.machine_row().as_deref().map(str::trim_end),
            Some(" ▾ Lab (4)                   ◐ away"),
        );

        // The time shows from one minute on, and changes when the label does.
        assert!(!window.wait(SINK - HOLD - Duration::from_millis(1)));
        assert!(window.wait(Duration::from_millis(1)));
        assert_eq!(window.agent_names(), order, "`spaces` is no priority order");
        for (time, label) in [
            (secs(0), "away 1m"),
            (secs(120), "away 3m"),
            (secs(57 * 60), "away 1h"),
            (secs(2 * 86_400), "away 2d"),
        ] {
            window.wait(time);
            let frame = window.draw();
            assert!(text(&frame, window.agent("asker")).ends_with(label));
            assert!(window.machine_row().is_some_and(|row| row.contains(label)));
            let merged_label = text(&frame, window.space("asker")).ends_with(label);
            assert_eq!(merged_label, grouping == MERGED);
        }
    }
}

#[test]
fn a_priority_order_puts_ghosts_last_after_a_minute() {
    let mut config = config(MERGED, PRIORITY);
    config.ui.workspace_sort = WorkspaceSortConfig::Priority;
    let mut window = Window::new(&config);
    let in_place = window.agent_names();
    assert_eq!(in_place[0], "asker");
    let spaces = window.space_names();
    window.lose();
    window.wait(SINK - Duration::from_millis(1));
    assert_eq!(window.agent_names(), in_place);
    assert_eq!(window.space_names(), spaces);
    assert!(window.wait(Duration::from_millis(1)));
    let last = ["asker", "waiter", "builder", "resting"];
    assert_eq!(window.agent_names()[3..], last);
    assert_eq!(window.space_names()[3..], last);

    window.back(lab("boot-2", &LAB));
    assert_eq!(window.agent_names(), in_place);
    assert_eq!(window.space_names(), spaces);
}

#[test]
fn pins_do_not_hold_a_ghost_above_the_other_rows() {
    let mut window = Window::new(&config(PER_HOST, PRIORITY));
    let mut snapshot = lab("boot-2", &LAB);
    snapshot.revision += 1;
    let facts = snapshot.resource_facts.as_mut().expect("facts");
    facts.pane_pins = Some([("resting".to_owned(), 1)].into_iter().collect());
    window.back(snapshot);
    let in_place = window.agent_names();
    assert_eq!(in_place[0], "resting");
    window.lose();
    window.wait(HOLD);
    assert_eq!(window.agent_names(), in_place);
    window.wait(SINK);
    let last = ["asker", "waiter", "builder", "resting"];
    assert_eq!(window.agent_names()[3..], last);
    // In a list that keeps the order of the machines the pin counts on.
    window.state.config.agent_panel_sort = SPACES;
    assert_eq!(window.agent_names()[0], "resting");
}

#[test]
fn a_ghost_is_not_counted_and_does_not_move() {
    let mut config = config(PER_HOST, SPACES);
    config.ui.bar_style = BarStyleConfig::Color;
    // The dots are the same for a blocked and a working agent.
    config.ui.status_indicators = crate::config::StatusIndicatorStyle::Symbols;
    let mut window = Window::new(&config);
    let counts = |window: &mut Window| {
        let frame = window.draw();
        let agents = window.state.hits.agent_header;
        let spaces = Rect::new(0, window.state.hits.workspace_body.y - 2, 36, 1);
        [spaces, Rect::new(agents.x, agents.y, 36, 1)].map(|rect| text(&frame, rect))
    };
    let blocked = window.state.config.state_icon(AgentStatus::Blocked);
    let blocked = format!("{blocked} 1");
    let working = |window: &Window, count: usize| {
        let icon = window.state.config.state_icon(AgentStatus::Working);
        format!("{icon} {count}")
    };
    let online = counts(&mut window);
    for header in &online {
        assert!(header.contains(&blocked), "{header}");
        assert!(header.contains(&working(&window, 2)), "{header}");
    }
    window.lose();
    window.wait(HOLD - secs(1));
    assert_eq!(counts(&mut window), online);
    window.wait(secs(1));
    let away = counts(&mut window);
    assert!(away[1].contains("agents (7)"), "{away:?}");
    for header in &away {
        assert!(!header.contains(&blocked), "{header}");
        assert!(header.contains(&working(&window, 1)), "{header}");
    }

    let ghosts = |window: &mut Window| {
        let frame = window.draw();
        ["builder", "waiter"]
            .map(|name| [window.agent(name), window.space(name)].map(|rect| text(&frame, rect)))
    };
    let before = ghosts(&mut window);
    for _ in 0..20 {
        window.state.config.spinner_frame = window.state.config.spinner_frame.wrapping_add(1);
        assert_eq!(ghosts(&mut window), before);
    }
    // With nothing else at work the shared tick stops.
    let here = machine("boot-1", &[("reviewer", AgentStatus::Idle, 1)], "");
    window.state.set_snapshot(Box::new(here));
    window.draw();
    window.state.activity_deadline = None;
    assert!(!window.state.tick_activity(window.now));
    assert_eq!(window.state.activity_deadline, None);
}

/// What a key does: the pane or space it goes to.
pub(super) fn target(window: &mut Window, action: KeybindAction) -> Option<String> {
    let mut outcome = ClientShellInput::default();
    window
        .state
        .record_binding(KeybindMatch::Action(action), &mut outcome);
    use crate::api::schema::Method;
    outcome.actions.iter().find_map(|action| match action {
        ClientShellAction::Endpoint { request, .. } => match &request.method {
            Method::PaneFocus(target) => Some(target.pane_id.clone()),
            Method::WorkspaceFocus(target) => Some(target.workspace_id.clone()),
            _ => None,
        },
        ClientShellAction::ActivateEndpoint {
            target:
                Some(
                    ClientEndpointFocusTarget::Pane(id) | ClientEndpointFocusTarget::Workspace(id),
                ),
            ..
        } => Some(id.clone()),
        _ => None,
    })
}

#[test]
fn numbers_and_keys_agree_with_the_rows() {
    let mut window = Window::new(&config(MERGED, SPACES));
    let number = |window: &mut Window, rect: Rect| {
        let frame = window.draw();
        let second = Rect::new(rect.x, rect.y + 1, 3, 1);
        text(&frame, second).trim().parse::<usize>().ok()
    };
    window.draw();
    window.lose();

    // The numbers hold with the rows. A held row does not take the way in.
    let rect = window.agent("painter");
    assert_eq!(number(&mut window, rect), Some(7));
    let agent = |index| KeybindAction::FocusAgent(index);
    let space = |index| KeybindAction::SwitchWorkspace(index);
    assert_eq!(target(&mut window, agent(6)).as_deref(), Some("painter"));
    assert_eq!(
        target(&mut window, space(6)).as_deref(),
        Some("space_painter")
    );
    let refused = [agent(2), space(2)];
    for action in refused {
        assert!(window
            .state
            .indexed_navigation_target_exists(&KeybindMatch::Action(action)));
        assert_eq!(target(&mut window, action), None);
        assert!(
            window.state.visible_endpoint_notice.is_some() || {
                // A saved machine is asked to connect at once instead.
                !window.state.take_machine_retries().is_empty()
            }
        );
        window.state.visible_endpoint_notice = None;
    }

    for (time, painter) in [(secs(0), 7), (HOLD, 3), (SINK, 3)] {
        window.wait(time);
        window.draw();
        let rows = [window.agent("painter"), window.space("painter")];
        for rect in rows {
            assert_eq!(number(&mut window, rect), Some(painter));
        }
        if painter == 3 {
            let rows = [window.agent("asker"), window.space("asker")];
            for rect in rows {
                assert_eq!(number(&mut window, rect), None);
            }
            assert_eq!(target(&mut window, agent(2)).as_deref(), Some("painter"));
            assert_eq!(
                target(&mut window, space(2)).as_deref(),
                Some("space_painter")
            );
            assert_eq!(target(&mut window, agent(3)), None);
            assert_eq!(target(&mut window, space(3)), None);
        }
        // Next and previous never stop at a row they cannot open.
        for action in [KeybindAction::NextAgent, KeybindAction::PreviousAgent] {
            let next = target(&mut window, action);
            assert!(["reviewer", "painter"].contains(&next.as_deref().unwrap_or("none")));
        }
        assert_eq!(
            target(&mut window, KeybindAction::PreviousWorkspace).as_deref(),
            Some("space_painter")
        );
    }
}

/// Number 0 is the space the user looks for by its key, so its machine keeps it
/// as long as its rows are in the list.
#[test]
fn number_zero_stays_with_a_ghost_until_it_sinks() {
    let mut config = config(MERGED, SPACES);
    config.ui.workspace_sort = WorkspaceSortConfig::Priority;
    config.ui.sidebar.spaces.zero = Some("resting".into());
    let mut window = Window::new(&config);
    let mut snapshot = lab("boot-2", &LAB);
    let facts = snapshot.resource_facts.as_mut().expect("facts");
    facts.workspace_pins = Some([("space_resting".to_owned(), 1)].into_iter().collect());
    window.back(snapshot);
    let zero = |window: &Window| window.state.zero_space().map(|(_, id)| id);
    for time in [secs(0), HOLD] {
        window.lose();
        window.wait(time);
        assert_eq!(window.space_names()[0], "resting");
        assert_eq!(zero(&window).as_deref(), Some("space_resting"));
    }
    window.wait(SINK);
    assert_eq!(window.space_names()[3], "resting", "first of its own list");
    assert_eq!(zero(&window), None);
}

#[test]
fn a_ghost_is_never_in_the_idle_line() {
    let mut config = config(PER_HOST, SPACES);
    config.ui.agent_panel_fold_idle = true;
    let mut window = Window::new(&config);
    let folded = ["writer", "asker", "builder", "waiter"];
    assert_eq!(window.agent_names(), folded);
    window.lose();
    assert_eq!(window.agent_names(), folded);
    window.wait(HOLD);
    let shown = ["writer", "asker", "builder", "waiter", "resting"];
    assert_eq!(window.agent_names(), shown);
    window.back(lab("boot-2", &LAB));
    assert_eq!(window.agent_names(), folded);
}

#[test]
fn a_row_that_is_back_is_lit_for_a_moment() {
    for (grouping, collapsed) in [
        (PER_HOST, false),
        (PER_HOST, true),
        (MERGED, false),
        (MERGED, true),
    ] {
        let mut window = Window::new(&config(grouping, SPACES));
        window.state.sidebar_collapsed = collapsed;
        let before = window.draw();
        window.lose();
        window.wait(HOLD);
        window.back(lab("boot-2", &LAB));
        let frame = window.draw();
        for name in ["asker", "builder", "waiter", "resting"] {
            assert!(lit(&window, &frame, window.agent(name)), "{name}");
            assert!(lit(&window, &frame, window.space(name)), "{name}");
        }
        assert!(!lit(&window, &frame, window.agent("painter")));
        assert!(!lit(&window, &frame, window.space("painter")));
        assert!(!window.wait(LIT - Duration::from_millis(1)));
        assert!(window.wait(Duration::from_millis(1)));
        assert!(window.draw() == before);
        assert_eq!(window.state.ghost_deadline, None);
    }
}

/// The snapshot can come before the link counts as online.
#[test]
fn the_order_of_status_and_snapshot_does_not_matter() {
    let mut window = Window::new(&config(PER_HOST, SPACES));
    window.lose();
    window.wait(HOLD);
    window
        .state
        .set_endpoint_snapshot(&window.lab, Box::new(lab("boot-2", &LAB)));
    window.status(ClientEndpointStatus::Online);
    let frame = window.draw();
    assert!(lit(&window, &frame, window.agent("asker")));
}

pub(super) fn status_of(window: &Window, name: &str) -> AgentStatus {
    let mut endpoints = window.state.endpoints.iter();
    let endpoint = endpoints.find(|endpoint| endpoint.endpoint_id == window.lab);
    let snapshot = endpoint.and_then(|endpoint| endpoint.snapshot.as_deref());
    let mut agents = snapshot.expect("snapshot").agents.iter();
    let agent = agents.find(|agent| agent.pane_id == name);
    agent.expect("agent").agent_status
}

/// `Lab` started again: other panes, other counters. The conversations and the
/// names say who is who.
#[test]
fn an_agent_that_finished_while_away_is_not_seen_yet() {
    let identity = |key: &str, reference: Option<&str>| ClientAgentIdentity {
        pane_key: Some(key.into()),
        conversation: reference.map(|reference| ClientAgentConversation {
            agent: "pi".into(),
            reference: reference.into(),
        }),
        name_is_title: None,
    };
    let named = |mut snapshot: ClientShellSnapshot, panes: &[(&str, &str, Option<&str>)]| {
        let facts = snapshot.resource_facts.as_mut().expect("facts");
        facts.agent_identities = Some(
            panes
                .iter()
                .map(|(pane, key, reference)| ((*pane).into(), identity(key, *reference)))
                .collect(),
        );
        snapshot
    };
    let mut window = Window::new(&config(PER_HOST, PRIORITY));
    let mut before = named(
        lab("boot-2", &LAB),
        &[
            ("asker", "key-1", Some("talk-1")),
            ("builder", "key-2", Some("talk-2")),
            ("waiter", "key-3", None),
            ("resting", "key-4", Some("talk-4")),
        ],
    );
    before.revision += 1;
    window.back(before);
    window.lose();
    window.wait(SINK);

    let after = [
        ("asker", AgentStatus::Blocked, 1),
        ("builder-2", AgentStatus::Idle, 1),
        ("waiter-2", AgentStatus::Idle, 1),
        ("resting", AgentStatus::Idle, 1),
        ("newcomer", AgentStatus::Idle, 1),
    ];
    let restarted = |revision| {
        let mut snapshot = named(
            lab("boot-9", &after),
            &[
                ("asker", "key-1", Some("talk-1")),
                ("builder-2", "key-7", Some("talk-2")),
                ("waiter-2", "key-8", None),
                ("resting", "key-4", Some("talk-4")),
                ("newcomer", "key-9", None),
            ],
        );
        for agent in &mut snapshot.agents {
            if agent.pane_id == "waiter-2" {
                agent.name = Some("waiter".into());
            }
        }
        for pane in &mut snapshot.panes {
            if pane.pane_id == "waiter-2" {
                pane.cwd = Some("/work/waiter".into());
            }
        }
        snapshot.revision = revision;
        snapshot
    };
    window.back(restarted(1));
    let expect = |window: &Window| {
        for (name, status) in [
            ("asker", AgentStatus::Blocked),
            ("builder-2", AgentStatus::Done),
            ("waiter-2", AgentStatus::Done),
            ("resting", AgentStatus::Idle),
            ("newcomer", AgentStatus::Idle),
        ] {
            assert_eq!(status_of(window, name), status, "{name}");
        }
    };
    expect(&window);
    let frame = window.draw();
    for (name, back) in [
        ("asker", true),
        ("builder-2", true),
        ("waiter-2", true),
        ("resting", true),
        ("newcomer", false),
    ] {
        let rect = window.agent(name);
        assert_eq!(lit(&window, &frame, rect), back, "{name}");
    }

    // The server does not know about it, so its next snapshots do not say so.
    window
        .state
        .set_endpoint_snapshot(&window.lab, Box::new(restarted(2)));
    expect(&window);
    // Until somebody looks.
    for endpoint in &mut window.state.endpoints {
        if let Some(snapshot) = endpoint.snapshot.as_deref_mut() {
            endpoint
                .agent_presentation
                .acknowledge_agents(snapshot, None);
        }
    }
    assert_eq!(status_of(&window, "builder-2"), AgentStatus::Idle);
}

/// A server that started again finds its agents one by one.
#[test]
fn an_agent_that_turns_up_later_is_lit_and_not_seen_yet() {
    let resumed = |agents: usize, revision| {
        let after = [
            ("asker", AgentStatus::Blocked, 1),
            ("builder", AgentStatus::Idle, 2),
            ("waiter", AgentStatus::Idle, 3),
        ];
        let mut snapshot = lab("boot-9", &after[..agents]);
        snapshot.revision = revision;
        snapshot
    };
    let mut window = Window::new(&config(PER_HOST, SPACES));
    window.lose();
    window.wait(HOLD);
    window.back(resumed(1, 1));
    window.wait(LIT);
    let send = |window: &mut Window, snapshot| {
        let id = window.lab.clone();
        window.state.set_endpoint_snapshot(&id, Box::new(snapshot));
        window.wait(secs(0));
        window.draw()
    };
    let frame = send(&mut window, resumed(2, 2));
    assert!(lit(&window, &frame, window.agent("builder")));
    assert!(!lit(&window, &frame, window.agent("asker")));
    assert_eq!(status_of(&window, "builder"), AgentStatus::Done);
    assert!(!window.wait(LIT - Duration::from_millis(1)));
    assert!(window.wait(Duration::from_millis(1)));
    let frame = window.draw();
    assert!(!lit(&window, &frame, window.agent("builder")));

    // After a minute it is a new agent like any other.
    window.wait(SEARCH);
    assert_eq!(window.state.ghost_deadline, None);
    let frame = send(&mut window, resumed(3, 3));
    assert!(!lit(&window, &frame, window.agent("waiter")));
    assert_eq!(status_of(&window, "waiter"), AgentStatus::Idle);

    // The same server had all its agents in the first snapshot. One that starts
    // after that is another one.
    let mut window = Window::new(&config(PER_HOST, SPACES));
    window.lose();
    window.wait(HOLD);
    window.back(lab("boot-2", &LAB[..3]));
    window.wait(LIT);
    assert_eq!(window.state.ghost_deadline, None);
    let frame = send(&mut window, lab("boot-2", &LAB));
    assert!(!lit(&window, &frame, window.agent("resting")));
}

/// A link that drops again before the machine has sent anything is one loss.
#[test]
fn a_link_that_drops_again_at_once_still_returns_its_ghosts() {
    let mut window = Window::new(&config(PER_HOST, SPACES));
    window.lose();
    window.wait(SINK);
    window.status(ClientEndpointStatus::Online);
    window.wait(secs(1));
    window.lose();
    window.wait(secs(1));
    window.back(lab("boot-2", &LAB));
    let frame = window.draw();
    assert!(lit(&window, &frame, window.agent("asker")));

    // The clock was stopped, as in a laptop that slept: the time counts.
    let mut window = Window::new(&config(PER_HOST, SPACES));
    window.lose();
    window.now += secs(3600);
    window.back(lab("boot-2", &LAB));
    let frame = window.draw();
    assert!(lit(&window, &frame, window.agent("asker")));
}

#[test]
fn the_narrow_layout_has_no_ghosts() {
    let screens = |ghosts: GhostsConfig, grouping| {
        let mut config = config(grouping, PRIORITY);
        config.ui.ghosts = ghosts;
        let mut window = Window::new(&config);
        window.state.mode = ClientShellMode::Navigate;
        window.lose();
        [secs(0), HOLD, SINK, secs(600)].map(|time| {
            window.wait(time);
            window.state.compose(44, 60).expect("frame");
            assert!(window.state.mobile_layout_active());
            let frame = window.state.compose(44, 60).expect("frame").frame;
            let spaces = window.state.lists().spaces();
            let rows = spaces.flat_map(|list| list.rows());
            let targets = rows
                .map(|row| {
                    let id = row.workspace().workspace_id.clone();
                    (row.machine.index, id, row.entry.visible_index)
                })
                .collect::<Vec<_>>();
            let previous = target(&mut window, KeybindAction::FocusAgent(2));
            (frame, targets, previous)
        })
    };
    for grouping in [PER_HOST, MERGED] {
        let off = screens(GhostsConfig::Off, grouping);
        assert!(frame_rows(&off[0].0).iter().any(|row| row.contains("Lab")));
        assert!(screens(GhostsConfig::Away, grouping) == off);
    }
}

#[test]
fn a_disabled_machine_and_one_that_never_answered_make_no_ghost() {
    let mut window = Window::new(&config(PER_HOST, SPACES));
    window.lose();
    window.wait(HOLD);
    window.status(ClientEndpointStatus::Disabled);
    assert_eq!(window.state.ghost_deadline, None);
    assert!(!window.machine_row().is_some_and(|row| row.contains("away")));

    let mut window = Window::new(&config(PER_HOST, SPACES));
    window.state.retire_endpoint(&window.lab);
    window.status(ClientEndpointStatus::Connecting);
    window.status(ClientEndpointStatus::Reconnecting);
    assert_eq!(window.state.ghost_deadline, None);
    assert!(!window.wait(SINK));
}

/// The client loop sleeps until the next change and not longer.
#[test]
fn the_timer_wakes_for_the_next_change() {
    let mut window = Window::new(&config(PER_HOST, SPACES));
    window.lose();
    let start = window.now;
    assert_eq!(window.state.ghost_deadline, Some(start + HOLD));
    let almost = start + HOLD - Duration::from_millis(30);
    assert!(window.state.timer_delay(almost) <= Duration::from_millis(30));
    window.wait(HOLD);
    assert_eq!(window.state.ghost_deadline, Some(start + SINK));
    window.wait(SINK);
    assert_eq!(window.state.ghost_deadline, Some(start + secs(120)));
}

#[test]
fn all_is_the_same_as_away_for_now() {
    let frames = [GhostsConfig::Away, GhostsConfig::All].map(|ghosts| {
        let mut config = config(MERGED, PRIORITY);
        config.ui.ghosts = ghosts;
        let mut window = Window::new(&config);
        window.lose();
        window.wait(SINK);
        window.draw()
    });
    assert!(frames[0] == frames[1]);
    for (text, ghosts) in [
        ("off", GhostsConfig::Off),
        ("away", GhostsConfig::Away),
        ("all", GhostsConfig::All),
    ] {
        let config: Config = toml::from_str(&format!("[ui]\nghosts = \"{text}\"")).expect("config");
        assert_eq!(config.ui.ghosts, ghosts);
    }
}
