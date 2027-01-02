//! The search field on top of the sidebar (fork issue 547): its state, its
//! results, its row, its keys and its mouse.
//!
//! The field is an overlay for the keyboard, paste and the one-at-a-time rule,
//! but it draws nothing over the panes: the sidebar renderers read it and draw
//! the results in place of their lists.

use super::move_picker::{list_chord, Chord};
use super::render::{display_width, put_text};
use super::search_rank::{quality, score, Field, FieldKind};
use super::search_use::{SearchUseAt, UseKey};
use super::state_presentation::Background;
use super::state_words::{self, StateWords};
use super::superspaces::panes::Choice;
use super::*;
use crate::protocol::{ClientShellAgent, ClientShellPane, ClientShellTab, CursorState};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

const LEAD: &str = " ⌕ ";
const LEAD_WIDTH: u16 = 3;
const PLACEHOLDER: &str = "search";
/// What a list without a result says.
pub(super) const NO_MATCH: &str = " no match";

/// What a result opens. The selection is one of these and not an index, so a
/// list that changes under it does not move it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SearchTarget {
    Space {
        endpoint_id: ClientEndpointId,
        workspace_id: String,
    },
    Pane {
        endpoint_id: ClientEndpointId,
        pane_id: String,
    },
    /// The superspace with this name, or `all`.
    Superspace(Choice),
}

impl SearchTarget {
    /// `None` for what is not counted.
    fn use_key(&self) -> Option<UseKey> {
        match self {
            Self::Space {
                endpoint_id,
                workspace_id,
            } => Some(UseKey::space(endpoint_id, workspace_id)),
            Self::Pane {
                endpoint_id,
                pane_id,
            } => Some(UseKey::pane(endpoint_id, pane_id)),
            Self::Superspace(_) => None,
        }
    }

    /// The same target in Go to. `None` for what that does not have.
    fn navigator(self) -> Option<ClientNavigatorTarget> {
        match self {
            Self::Space {
                endpoint_id,
                workspace_id,
            } => Some(ClientNavigatorTarget::Workspace {
                endpoint_id,
                workspace_id,
            }),
            Self::Pane {
                endpoint_id,
                pane_id,
            } => Some(ClientNavigatorTarget::Pane {
                endpoint_id,
                pane_id,
            }),
            Self::Superspace(_) => None,
        }
    }
}

/// How good a result is.
#[derive(Clone, Copy, Debug)]
struct Rank {
    /// How well the query matches its texts.
    quality: f64,
    /// That, times what use makes of it. A list is sorted by this.
    score: f64,
}

#[derive(Debug)]
pub(super) struct SpaceResult {
    target: SearchTarget,
    rank: Rank,
    /// Its machine is online. A result of another machine cannot be opened.
    online: bool,
    pub(super) endpoint: usize,
    /// The space's entry as its list has it, with the same jump number, but flat.
    pub(super) entry: WorkspaceEntry,
}

#[derive(Debug)]
struct AgentResult {
    target: SearchTarget,
    rank: Rank,
    online: bool,
    /// It can be selected. An agent that stopped can be, on any machine.
    opens: bool,
}

/// The matches of a query, best first, machines that are not online last.
#[derive(Debug, Default)]
struct SearchResults {
    /// The superspaces by their place, `None` being `all`.
    superspaces: Vec<(SearchTarget, Option<usize>)>,
    spaces: Vec<SpaceResult>,
    agents: Vec<AgentResult>,
}

impl SearchResults {
    /// What the selection moves through: the superspaces, the spaces, the agents.
    fn targets(&self) -> impl Iterator<Item = &SearchTarget> {
        let superspaces = self.superspaces.iter().map(|(target, _)| target);
        superspaces.chain(self.rows())
    }

    /// The spaces, then the agents.
    fn rows(&self) -> impl Iterator<Item = &SearchTarget> {
        let spaces = self.spaces.iter().map(|row| (row.online, &row.target));
        let agents = self.agents.iter().map(|row| (row.opens, &row.target));
        spaces
            .chain(agents)
            .filter_map(|(online, target)| online.then_some(target))
    }
}

/// The scroll offsets of the two result lists, which are not those of the lists
/// they stand in for, and whether this draw brings the selection into view.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct ResultScroll {
    pub(super) spaces: usize,
    pub(super) agents: usize,
    pub(super) reveal: bool,
}

#[derive(Debug, Default)]
pub(super) struct SidebarSearch {
    query: TextEditor,
    selected: Option<SearchTarget>,
    results: SearchResults,
    scroll: ResultScroll,
    search_use: SearchUseAt,
}

impl SidebarSearch {
    /// Whether a query filters the lists. An empty one leaves them alone.
    pub(super) fn filtering(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// The places of the superspaces that match, and whether it is the selected one.
    pub(super) fn superspaces(&self) -> Vec<(Option<usize>, bool)> {
        let found = self.results.superspaces.iter();
        found
            .map(|(target, place)| (*place, self.selected.as_ref() == Some(target)))
            .collect()
    }

    pub(super) fn spaces(&self) -> &[SpaceResult] {
        &self.results.spaces
    }

    /// The space results of a client with one machine, `snapshot`.
    pub(super) fn entries_in(&self, snapshot: &ClientShellSnapshot) -> Vec<WorkspaceEntry> {
        self.results
            .spaces
            .iter()
            .map(|row| row.entry)
            .filter(|entry| entry.index < snapshot.workspaces.len())
            .collect()
    }

    /// The agent results as (machine, pane id).
    pub(super) fn agents(&self) -> impl Iterator<Item = (&ClientEndpointId, &str)> {
        self.results
            .agents
            .iter()
            .filter_map(|row| match &row.target {
                SearchTarget::Pane {
                    endpoint_id,
                    pane_id,
                } => Some((endpoint_id, pane_id.as_str())),
                SearchTarget::Space { .. } | SearchTarget::Superspace(_) => None,
            })
    }

    pub(super) fn selects_space(&self, endpoint: &ClientEndpointId, id: &str) -> bool {
        matches!(&self.selected, Some(SearchTarget::Space { endpoint_id, workspace_id })
            if endpoint_id == endpoint && workspace_id == id)
    }

    pub(super) fn selects_pane(&self, endpoint: &ClientEndpointId, id: &str) -> bool {
        matches!(&self.selected, Some(SearchTarget::Pane { endpoint_id, pane_id })
            if endpoint_id == endpoint && pane_id == id)
    }

    /// Whether this draw brings the selection into view.
    pub(super) fn reveals(&self) -> bool {
        self.scroll.reveal
    }

    /// After a draw: where it left the results.
    pub(super) fn finish_draw(&mut self, scroll: ResultScroll) {
        self.scroll = ResultScroll {
            reveal: false,
            ..scroll
        };
    }

    /// Selects the best result when the selected one is gone. A superspace is it
    /// only when nothing else matches.
    fn settle(&mut self) {
        let gone = self
            .selected
            .as_ref()
            .is_none_or(|selected| !self.results.targets().any(|target| target == selected));
        if gone {
            let agent = self.better_agent().map(|row| &row.target);
            self.selected = agent
                .or_else(|| self.results.rows().next())
                .or_else(|| self.results.targets().next())
                .cloned();
            self.scroll.reveal = true;
        }
    }

    /// The first agent, when its texts match better than those of any space and its
    /// score is above that of the first one. An agent also matches by the name of its
    /// space, so equal is not better, and neither is one that is only used more. Who
    /// asks for a state looks for an agent.
    fn better_agent(&self) -> Option<&AgentResult> {
        let agent = self.results.agents.iter().find(|row| row.online)?;
        let mut spaces = self.results.spaces.iter().filter(|row| row.online);
        let (states, _) = StateWords::split(&self.query);
        let better = spaces.all(|space| {
            agent.rank.quality > space.rank.quality && agent.rank.score > space.rank.score
        });
        (better || states.any()).then_some(agent)
    }

    /// The next or previous agent, past the spaces. From a space, or from no
    /// selection, that is the first or the last one.
    fn step_agent(&mut self, forward: bool) {
        let agents = self
            .results
            .agents
            .iter()
            .filter(|row| row.opens)
            .map(|row| &row.target)
            .collect::<Vec<_>>();
        let Some(last) = agents.len().checked_sub(1) else {
            return;
        };
        let current = agents
            .iter()
            .position(|target| Some(*target) == self.selected.as_ref());
        let next = match (current, forward) {
            (Some(at), true) if at < last => at + 1,
            (Some(at), false) if at > 0 => at - 1,
            (_, true) => 0,
            (_, false) => last,
        };
        let next = agents[next].clone();
        self.selected = Some(next);
        self.scroll.reveal = true;
    }

    fn step(&mut self, forward: bool) {
        let targets = self.results.targets().collect::<Vec<_>>();
        if targets.is_empty() {
            return;
        }
        let current = targets
            .iter()
            .position(|target| Some(*target) == self.selected.as_ref())
            .unwrap_or(0);
        let delta = if forward { 1 } else { targets.len() - 1 };
        let next = targets[(current + delta) % targets.len()].clone();
        self.selected = Some(next);
        self.scroll.reveal = true;
    }
}

/// The rank of one result, `None` when it does not match.
fn result_rank(
    query: &str,
    names: &[&str],
    titles: &[&str],
    details: &[&str],
    target: &SearchTarget,
    search_use: &SearchUseAt,
) -> Option<Rank> {
    let fields = [
        (names, FieldKind::Name),
        (titles, FieldKind::Title),
        (details, FieldKind::Detail),
    ]
    .into_iter()
    .flat_map(|(texts, kind)| texts.iter().map(move |text| Field { text, kind }))
    .collect::<Vec<_>>();
    let quality = quality(query, &fields)?;
    let boost = target.use_key().map(|key| search_use.boost(query, &key));
    let score = score(quality, boost.unwrap_or(1.0));
    Some(Rank { quality, score })
}

fn space_rank(
    query: &str,
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
    machine: Option<&str>,
    target: &SearchTarget,
    search_use: &SearchUseAt,
) -> Option<Rank> {
    let head = snapshot
        .resource_facts
        .as_ref()
        .and_then(|facts| facts.workspace_heads.as_ref())
        .and_then(|heads| heads.get(&workspace.workspace_id))
        .map(|head| head.label.as_str())
        .or(workspace.branch.as_deref());
    // The list shows a linked worktree under its branch.
    let branch_name = head.filter(|_| {
        !workspace.custom_label
            && workspace
                .worktree
                .as_ref()
                .is_some_and(|worktree| worktree.is_linked_worktree)
    });
    let names = [Some(workspace.label.as_str()), branch_name];
    let titles = [head];
    let details = [
        Some(workspace.new_workspace_cwd.as_str()),
        Some(workspace.workspace_id.as_str()),
        machine,
    ];
    result_rank(
        query,
        &present(&names),
        &present(&titles),
        &present(&details),
        target,
        search_use,
    )
}

/// The parts of one machine's snapshot by id, so that scoring its agents reads
/// it once and not once per agent.
struct Lookup<'a> {
    workspaces: HashMap<&'a str, &'a ClientShellWorkspace>,
    tabs: HashMap<&'a str, &'a ClientShellTab>,
    panes: HashMap<&'a str, &'a ClientShellPane>,
}

impl<'a> Lookup<'a> {
    fn new(snapshot: &'a ClientShellSnapshot) -> Self {
        let workspaces = snapshot.workspaces.iter();
        let tabs = snapshot.tabs.iter();
        let panes = snapshot.panes.iter();
        Self {
            workspaces: workspaces
                .map(|workspace| (workspace.workspace_id.as_str(), workspace))
                .collect(),
            tabs: tabs.map(|tab| (tab.tab_id.as_str(), tab)).collect(),
            panes: panes.map(|pane| (pane.pane_id.as_str(), pane)).collect(),
        }
    }
}

fn agent_rank(
    query: &str,
    lookup: &Lookup<'_>,
    agent: &ClientShellAgent,
    machine: Option<&str>,
    target: &SearchTarget,
    search_use: &SearchUseAt,
) -> Option<Rank> {
    let workspace = lookup.workspaces.get(agent.workspace_id.as_str());
    let tab = lookup.tabs.get(agent.tab_id.as_str());
    let pane = lookup.panes.get(agent.pane_id.as_str());
    let names = [
        workspace.map(|workspace| workspace.label.as_str()),
        agent.name.as_deref(),
        pane.and_then(|pane| pane.label.as_deref()),
    ];
    let titles = [
        agent.title.as_deref(),
        agent
            .terminal_title_stripped
            .as_deref()
            .or(agent.terminal_title.as_deref()),
        tab.map(|tab| tab.label.as_str()),
        workspace.and_then(|workspace| workspace.branch.as_deref()),
        agent.agent.as_deref(),
        agent.display_agent.as_deref(),
    ];
    let details = [
        pane.and_then(|pane| pane.foreground_cwd.as_deref()),
        pane.and_then(|pane| pane.cwd.as_deref()),
        Some(agent.pane_id.as_str()),
        machine,
    ];
    result_rank(
        query,
        &present(&names),
        &present(&titles),
        &present(&details),
        target,
        search_use,
    )
}

fn present<'a>(fields: &[Option<&'a str>]) -> Vec<&'a str> {
    fields.iter().copied().flatten().collect()
}

/// Best first, machines that are not online last. Equal scores keep the order
/// of the list.
fn ranked<T>(mut scored: Vec<(f64, T)>, online: impl Fn(&T) -> bool) -> Vec<T> {
    scored.sort_by(|(left, left_row), (right, right_row)| {
        online(right_row)
            .cmp(&online(left_row))
            .then(right.total_cmp(left))
    });
    scored.into_iter().map(|(_, row)| row).collect()
}

/// The row of the field and what is left of the sidebar for its two lists.
pub(super) fn split_sidebar(area: Rect, shown: bool) -> (Rect, Rect) {
    if !shown || area.width < 2 || area.height < 2 {
        return (Rect::default(), area);
    }
    (
        Rect::new(area.x, area.y, area.width - 1, 1),
        Rect::new(area.x, area.y + 1, area.width, area.height - 1),
    )
}

fn text_area(row: Rect) -> Rect {
    let lead = LEAD_WIDTH.min(row.width);
    Rect::new(row.x + lead, row.y, row.width - lead, row.height)
}

/// Draws the field: dim when it is not in use, `search` is `None` then.
pub(super) fn render_field(
    buffer: &mut Buffer,
    row: Rect,
    search: Option<&SidebarSearch>,
    palette: &Palette,
) {
    if row.is_empty() {
        return;
    }
    let dim = Style::default().fg(palette.overlay0);
    let lead = if search.is_some() {
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        dim
    };
    put_text(buffer, row.x, row.y, row.width, LEAD, lead);
    let text = text_area(row);
    match search.filter(|search| !search.query.is_empty()) {
        Some(search) => {
            text_editor::render(
                buffer,
                text,
                &search.query,
                Style::default().fg(palette.text),
            );
            render_state_hint(buffer, text, &search.query, dim);
        }
        None => put_text(buffer, text.x, text.y, text.width, PLACEHOLDER, dim),
    }
}

/// What is left of a state word, at the caret, when that is at the end of the
/// query and `area` has room for it. Returns its width.
pub(super) fn render_state_hint(
    buffer: &mut Buffer,
    area: Rect,
    query: &TextEditor,
    style: Style,
) -> u16 {
    let at = display_width(query);
    if query.viewport(area.width).1 != at {
        return 0;
    }
    match state_words::hint(query).map(|hint| (hint, display_width(hint))) {
        Some((hint, width)) if at + width <= area.width => {
            put_text(buffer, area.x + at, area.y, width, hint, style);
            width
        }
        _ => 0,
    }
}

pub(super) fn render_no_match(buffer: &mut Buffer, body: Rect, palette: &Palette) {
    render_empty(buffer, body, NO_MATCH, palette);
}

/// Says in place of the first row why there is none.
pub(super) fn render_empty(buffer: &mut Buffer, body: Rect, text: &str, palette: &Palette) {
    if !body.is_empty() {
        put_text(
            buffer,
            body.x,
            body.y,
            body.width,
            text,
            Style::default()
                .fg(palette.overlay0)
                .add_modifier(Modifier::DIM),
        );
    }
}

/// The background of a drawn agent result: the cursor's, or the focused row's
/// next to it.
pub(super) fn mark_agent_result(
    buffer: &mut Buffer,
    rect: Rect,
    selected: bool,
    focused: bool,
    palette: &Palette,
) {
    let background = if selected {
        super::sidebar::workspace_selection_background(palette)
    } else if focused {
        super::sidebar::workspace_active_background(palette, true)
    } else {
        return;
    };
    buffer.set_style(rect, Style::default().bg(background));
}

impl ClientShellState {
    pub(super) fn sidebar_search(&self) -> Option<&SidebarSearch> {
        match self.overlay.as_ref() {
            Some(ClientShellOverlay::SidebarSearch(search)) => Some(search),
            _ => None,
        }
    }

    fn sidebar_search_mut(&mut self) -> Option<&mut SidebarSearch> {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::SidebarSearch(search)) => Some(search),
            _ => None,
        }
    }

    /// Whether the open sidebar has the row of the field.
    pub(super) fn sidebar_search_row_shown(&self, layout: ClientShellLayout) -> bool {
        (self.config.sidebar_search || self.sidebar_search().is_some())
            && self.sidebar_has_search_room(layout)
    }

    fn sidebar_has_search_room(&self, layout: ClientShellLayout) -> bool {
        !self.sidebar_collapsed && layout.sidebar.width > 0
    }

    /// The scroll offsets a draw of the results starts from, `None` when the
    /// lists show.
    pub(super) fn search_result_scroll(&self) -> Option<ResultScroll> {
        self.sidebar_search()
            .filter(|search| search.filtering())
            .map(|search| search.scroll)
    }

    /// Where the caret of the field is, while it is in use and drawn.
    pub(super) fn sidebar_search_cursor(&self) -> Option<CursorState> {
        let text = text_area(self.hits.sidebar_search);
        let search = self.sidebar_search().filter(|_| !text.is_empty())?;
        let (_, column) = search.query.viewport(text.width);
        Some(CursorState {
            x: text.x + column,
            y: text.y,
            visible: true,
            shape: 0,
        })
    }

    /// Focuses the field, or opens Go to where the sidebar has no room for it.
    pub(super) fn open_sidebar_search(&mut self, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if matches!(
            self.mode,
            ClientShellMode::Prefix | ClientShellMode::Navigate | ClientShellMode::Resize
        ) {
            self.close_pane_labels();
            self.mode = self.copy_or_terminal_mode();
            self.navigate_workspace_id = None;
        }
        let (cols, rows) = self.last_composed_size.unwrap_or_default();
        if self.sidebar_has_search_room(self.layout(cols, rows)) {
            self.overlay = Some(ClientShellOverlay::SidebarSearch(SidebarSearch {
                search_use: self.search_use_now(),
                ..SidebarSearch::default()
            }));
        } else {
            self.open_navigator_overlay();
        }
    }

    /// Before a draw of a `cols`x`rows` window: the results of what the machines
    /// have now. Runs once per draw of the whole window while the field has a
    /// query, one pass over the spaces and one over the agents, as the lists it
    /// stands in for. Pane output does not draw the whole window (`surface_patch`). A window that lost the sidebar under the field goes on in Go to
    /// with the same query, so that what is typed does not reach the pane.
    pub(super) fn prepare_sidebar_search(&mut self, cols: u16, rows: u16) {
        let Some(search) = self.sidebar_search() else {
            return;
        };
        if self.sidebar_has_search_room(self.layout(cols, rows)) {
            self.refresh_sidebar_search();
            return;
        }
        let query = search.query.clone();
        self.open_navigator_overlay();
        if let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() {
            navigator.search_focused = true;
            if !query.is_empty() {
                navigator.query = query;
                navigator.selected = None;
            }
        }
    }

    fn refresh_sidebar_search(&mut self) {
        let Some(search) = self.sidebar_search() else {
            return;
        };
        let results = if search.filtering() {
            self.search_results(search.query.trim(), &search.search_use)
        } else {
            SearchResults::default()
        };
        if let Some(search) = self.sidebar_search_mut() {
            search.results = results;
            search.settle();
        }
    }

    fn search_results(&self, query: &str, search_use: &SearchUseAt) -> SearchResults {
        let (states, words) = StateWords::split(query);
        let query = words.as_str();
        let admitted = |snapshot: &ClientShellSnapshot, agent: &ClientShellAgent| {
            !states.any()
                || states.admit(
                    agent.agent_status,
                    Background::from_snapshot(snapshot, &agent.pane_id),
                )
        };
        // The spaces that hold an agent in a state the query asks for.
        let holding = self
            .endpoints
            .iter()
            .enumerate()
            .filter(|_| states.any())
            .filter_map(|(index, endpoint)| Some((index, endpoint.listed_snapshot()?)))
            .flat_map(|(index, snapshot)| {
                let agents = snapshot.agents.iter();
                agents
                    .filter(move |agent| admitted(snapshot, agent))
                    .map(move |agent| (index, agent.workspace_id.as_str()))
            })
            .collect::<HashSet<_>>();

        let several = self.endpoints.len() > 1;
        let machine = |endpoint: &'_ ClientShellEndpoint| several.then(|| endpoint.label.clone());
        let online = |endpoint: &ClientShellEndpoint| {
            endpoint.presence().looks_online() && endpoint.snapshot.is_some()
        };

        let mut spaces = Vec::new();
        for (index, entry) in self.search_space_entries() {
            let endpoint = &self.endpoints[index];
            let Some(snapshot) = endpoint.listed_snapshot() else {
                continue;
            };
            let workspace = &snapshot.workspaces[entry.index];
            if states.any() && !holding.contains(&(index, workspace.workspace_id.as_str())) {
                continue;
            }
            let target = SearchTarget::Space {
                endpoint_id: endpoint.endpoint_id.clone(),
                workspace_id: workspace.workspace_id.clone(),
            };
            let machine = machine(endpoint);
            if let Some(rank) = space_rank(
                query,
                snapshot,
                workspace,
                machine.as_deref(),
                &target,
                search_use,
            ) {
                spaces.push((
                    rank.score,
                    SpaceResult {
                        target,
                        rank,
                        online: online(endpoint),
                        endpoint: index,
                        entry,
                    },
                ));
            }
        }

        // The panel's own order first, then what an agent view leaves out. A search
        // also finds what the chosen superspace does not hold.
        let lists = super::list_order::Lists {
            fold: super::agent_fold::Fold::Off,
            stopped: super::agent_fold::Fold::Off,
            superspace: None,
            ..self.lists()
        };
        let listed = lists.agents().rows.into_iter();
        let listed = listed.map(|row| {
            let stopped = row.machine.presence == super::ghosts::Presence::Stopped;
            (row.machine.index, row.agent, stopped)
        });
        let every = self
            .endpoints
            .iter()
            .enumerate()
            .flat_map(|(index, endpoint)| {
                endpoint
                    .listed_snapshot()
                    .into_iter()
                    .flat_map(move |snapshot| {
                        snapshot
                            .agents
                            .iter()
                            .map(move |agent| (index, agent, false))
                    })
            });
        let lookups = self
            .endpoints
            .iter()
            .map(|endpoint| endpoint.listed_snapshot().map(Lookup::new))
            .collect::<Vec<_>>();
        let stopped_lookups = self
            .endpoints
            .iter()
            .map(|endpoint| Some(Lookup::new(&endpoint.stopped_rows()?.rows.snapshot)))
            .collect::<Vec<_>>();
        let mut seen = HashSet::new();
        let mut agents = Vec::new();
        for (index, agent, stopped) in listed.chain(every) {
            if !seen.insert((index, agent.pane_id.as_str())) {
                continue;
            }
            let endpoint = &self.endpoints[index];
            // An agent that stopped is in no state.
            let lookup = if stopped {
                stopped_lookups[index].as_ref().filter(|_| !states.any())
            } else {
                let snapshot = endpoint.listed_snapshot();
                let snapshot = snapshot.filter(|snapshot| admitted(snapshot, agent));
                lookups[index].as_ref().filter(|_| snapshot.is_some())
            };
            let Some(lookup) = lookup else {
                continue;
            };
            let target = SearchTarget::Pane {
                endpoint_id: endpoint.endpoint_id.clone(),
                pane_id: agent.pane_id.clone(),
            };
            let machine = machine(endpoint);
            if let Some(rank) = agent_rank(
                query,
                lookup,
                agent,
                machine.as_deref(),
                &target,
                search_use,
            ) {
                agents.push((
                    rank.score,
                    AgentResult {
                        target,
                        rank,
                        online: online(endpoint) && !stopped,
                        opens: online(endpoint) || stopped,
                    },
                ));
            }
        }
        let superspaces = self.config.superspaces.places();
        let superspaces = superspaces.filter(|_| !states.any()).filter_map(|place| {
            let target = SearchTarget::Superspace(self.config.superspaces.choice_at(place));
            let name = self.config.superspaces.title(place);
            let rank = result_rank(query, &[&*name], &[], &[], &target, search_use)?;
            Some((rank.score, (target, place)))
        });
        SearchResults {
            superspaces: ranked(superspaces.collect(), |_| true),
            spaces: ranked(spaces, |row| row.online),
            agents: ranked(agents, |row| row.online),
        }
    }

    /// Every space of every machine with a snapshot as (machine, entry): the
    /// drawn list first, then what a collapsed group hides. Flat, and numbered
    /// only where a jump key reaches it.
    fn search_space_entries(&self) -> Vec<(usize, WorkspaceEntry)> {
        let lists = super::list_order::Lists {
            collapsed: self.collapsed_groups(),
            ..self.lists()
        };
        let mut entries = Vec::new();
        for list in lists.spaces() {
            // Of the lists of one machine a key reaches that of the active one.
            let reached = list.machine.is_none_or(|machine| {
                let endpoint = &self.endpoints[machine];
                endpoint.endpoint_id == self.active_endpoint_id
                    && endpoint.presence().looks_online()
            });
            entries.extend(list.rows().into_iter().map(|mut row| {
                if !reached {
                    row.entry.visible_index = WorkspaceEntry::UNNUMBERED;
                }
                (row.machine.index, row.entry)
            }));
        }
        let listed = entries
            .iter()
            .map(|(endpoint, entry)| (*endpoint, entry.index))
            .collect::<HashSet<_>>();
        for (endpoint_index, endpoint) in self.endpoints.iter().enumerate() {
            let count = endpoint
                .listed_snapshot()
                .map_or(0, |snapshot| snapshot.workspaces.len());
            for index in (0..count).filter(|index| !listed.contains(&(endpoint_index, *index))) {
                entries.push((
                    endpoint_index,
                    WorkspaceEntry {
                        pin_rank: None,
                        visible_index: WorkspaceEntry::UNNUMBERED,
                        group_collapsed: None,
                        index,
                        indented: false,
                        last_child: false,
                    },
                ));
            }
        }
        for (_, entry) in &mut entries {
            entry.group_collapsed = None;
            entry.indented = false;
            entry.last_child = false;
        }
        entries
    }

    /// The query changed: its best result is selected.
    fn search_query_changed(&mut self) {
        if let Some(search) = self.sidebar_search_mut() {
            search.selected = None;
            search.scroll = ResultScroll::default();
        }
        self.refresh_sidebar_search();
    }

    pub(super) fn insert_sidebar_search_text(&mut self, text: &str) -> bool {
        let Some(search) = self.sidebar_search_mut() else {
            return false;
        };
        if search.query.insert(text) {
            self.search_query_changed();
        }
        true
    }

    fn close_sidebar_search(&mut self, outcome: &mut ClientShellInput) {
        if self.sidebar_search().is_some() {
            self.overlay = None;
            outcome.repaint = true;
        }
    }

    pub(super) fn route_sidebar_search_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        if self.config.keybinds.matches_prefix(key) {
            self.close_sidebar_search(outcome);
            self.start_prefix();
            return;
        }
        // A key without the prefix that opened the field closes it too.
        let toggle = &self.config.keybinds.keybinds.sidebar_search;
        if toggle.matches_direct_key(key) {
            self.close_sidebar_search(outcome);
            return;
        }
        let Some(search) = self.sidebar_search_mut() else {
            return;
        };
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        match (code, list_chord(code, modifiers, true)) {
            (KeyCode::Esc, _) if search.query.is_empty() => self.close_sidebar_search(outcome),
            (KeyCode::Esc, _) => {
                search.query.clear();
                self.search_query_changed();
                outcome.repaint = true;
            }
            (KeyCode::Enter, _) => self.accept_sidebar_search(outcome),
            (_, Some(chord @ (Chord::Prev | Chord::Next))) => {
                self.refresh_sidebar_search();
                if let Some(search) = self.sidebar_search_mut() {
                    search.step(chord == Chord::Next);
                }
                outcome.repaint = true;
            }
            // Beside `ctrl+/`; a plain `,` or `.` is text (fork issue 564).
            (KeyCode::Char(step @ (',' | '.')), _)
                if modifiers == crossterm::event::KeyModifiers::CONTROL =>
            {
                self.refresh_sidebar_search();
                if let Some(search) = self.sidebar_search_mut() {
                    search.step_agent(step == '.');
                }
                outcome.repaint = true;
            }
            _ => match search.query.handle_key(key) {
                Some(true) => {
                    self.search_query_changed();
                    outcome.repaint = true;
                }
                Some(false) => outcome.repaint = true,
                None => {}
            },
        }
    }

    fn accept_sidebar_search(&mut self, outcome: &mut ClientShellInput) {
        let Some(search) = self.sidebar_search() else {
            return;
        };
        if !search.filtering() {
            self.close_sidebar_search(outcome);
            return;
        }
        let selected = search.selected.clone();
        self.refresh_sidebar_search();
        outcome.repaint = true;
        // A result that went away since the last draw is not replaced by one
        // the person has not seen.
        let still = self
            .sidebar_search()
            .and_then(|search| search.selected.clone())
            .filter(|target| Some(target) == selected.as_ref());
        if let Some(target) = still {
            self.open_search_result(target, outcome);
        }
    }

    /// Goes to `target` and closes the field. A machine that is not online
    /// cannot be gone to: that says so and the field stays.
    fn open_search_result(&mut self, target: SearchTarget, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if let SearchTarget::Pane {
            endpoint_id,
            pane_id,
        } = &target
        {
            if self.is_stopped_agent(endpoint_id, pane_id) {
                if self.open_stopped_agent(endpoint_id, pane_id, outcome) {
                    self.close_sidebar_search(outcome);
                }
                return;
            }
        }
        let (endpoint_id, focus) = match target.clone() {
            SearchTarget::Superspace(choice) => {
                self.close_sidebar_search(outcome);
                if let Some(place) = self.config.superspaces.place_of(&choice) {
                    self.go_to_superspace(place, outcome);
                }
                return;
            }
            SearchTarget::Space {
                endpoint_id,
                workspace_id,
            } => (
                endpoint_id,
                ClientEndpointFocusTarget::Workspace(workspace_id),
            ),
            SearchTarget::Pane {
                endpoint_id,
                pane_id,
            } => (endpoint_id, ClientEndpointFocusTarget::Pane(pane_id)),
        };
        if !self.endpoint_is_online(&endpoint_id) {
            self.select_unready_machine(&endpoint_id, outcome);
            return;
        }
        if self.focus_or_activate(endpoint_id, focus, outcome) {
            let query = self.sidebar_search().map(|search| search.query.clone());
            if let (Some(query), Some(target)) = (query, target.navigator()) {
                self.record_search_pick(&query, &target, std::time::SystemTime::now());
            }
            self.close_sidebar_search(outcome);
        }
    }

    fn search_result_at(&self, point: (u16, u16)) -> Option<SearchTarget> {
        let pane = |endpoint_id: &ClientEndpointId, pane_id: &str| SearchTarget::Pane {
            endpoint_id: endpoint_id.clone(),
            pane_id: pane_id.to_owned(),
        };
        let hits = &self.hits;
        hits.workspaces
            .iter()
            .find(|hit| contains(hit.rect, point))
            .map(|hit| SearchTarget::Space {
                endpoint_id: hit.endpoint_id.clone(),
                workspace_id: hit.workspace_id.clone(),
            })
            .or_else(|| {
                hits.endpoint_agents
                    .iter()
                    .find(|(rect, _, _)| contains(*rect, point))
                    .map(|(_, endpoint_id, pane_id)| pane(endpoint_id, pane_id))
            })
            .or_else(|| {
                hits.agents
                    .iter()
                    .find(|(rect, _)| contains(*rect, point))
                    .map(|(_, pane_id)| pane(&self.active_endpoint_id, pane_id))
            })
    }

    /// A click on the field keeps it, one on a result opens it, and any other
    /// closes the field and does what it does without it. The wheel, and the
    /// scrollbars and edge rows of the results, scroll and leave the field open.
    pub(super) fn route_sidebar_search_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        if self.popup_pending {
            return;
        }
        let point = (mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Moved => {}
            MouseEventKind::Down(button) => {
                if contains(self.hits.sidebar_search, point) {
                    return;
                }
                let filtering = self.sidebar_search().is_some_and(SidebarSearch::filtering);
                // The collapse button is drawn over the last cell of the lists.
                if filtering
                    && button == MouseButton::Left
                    && !contains(self.hits.sidebar_toggle, point)
                {
                    let scrolls = contains(self.hits.workspace_scrollbar, point)
                        || contains(self.hits.agent_scrollbar, point)
                        || self
                            .hits
                            .overflow_edges
                            .iter()
                            .any(|(rect, ..)| contains(*rect, point));
                    if scrolls {
                        return self.mouse_behind_search(mouse, outcome);
                    }
                    if let Some(target) = self.search_result_at(point) {
                        return self.open_search_result(target, outcome);
                    }
                }
                self.close_sidebar_search(outcome);
                self.handle_mouse(mouse, outcome);
            }
            _ => self.mouse_behind_search(mouse, outcome),
        }
    }

    /// Handles `mouse` as if the field were closed, on the results' own scroll
    /// offsets while a query filters the lists.
    fn mouse_behind_search(&mut self, mouse: MouseEvent, outcome: &mut ClientShellInput) {
        let mut search = match self.overlay.take() {
            Some(ClientShellOverlay::SidebarSearch(search)) => search,
            other => {
                self.overlay = other;
                return;
            }
        };
        let filtering = search.filtering();
        let follow = (self.config.follow_workspace, self.config.follow_agent);
        if filtering {
            std::mem::swap(&mut self.workspace_scroll, &mut search.scroll.spaces);
            std::mem::swap(&mut self.agent_scroll, &mut search.scroll.agents);
        }
        self.handle_mouse(mouse, outcome);
        if filtering {
            std::mem::swap(&mut self.workspace_scroll, &mut search.scroll.spaces);
            std::mem::swap(&mut self.agent_scroll, &mut search.scroll.agents);
            (self.config.follow_workspace, self.config.follow_agent) = follow;
        }
        if self.overlay.is_none() {
            self.overlay = Some(ClientShellOverlay::SidebarSearch(search));
        }
    }
}
