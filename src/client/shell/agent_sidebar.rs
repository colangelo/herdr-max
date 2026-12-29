use std::collections::HashMap;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
    widgets::{Paragraph, Widget},
};

use super::agent_fold::{FoldLine, Folded, PanelRows};
use super::ghosts::Presence;
use super::list_order::{Lists, Machine};
use super::sidebar_bars::BarState;
use super::sidebar_chrome::Counted;
use super::state_presentation::Background;
use super::*;

pub(super) struct AgentRow {
    pub(super) todos: crate::ui::TodoDisplaySummary,
    pub(super) state_change_seq: u64,
    pub(super) background: Background,
    pub(super) jump_index: usize,
    pub(super) pin_rank: Option<usize>,
    pub(super) endpoint_id: ClientEndpointId,
    presence: Presence,
    pub(super) pane_id: String,
    pub(super) status: crate::api::schema::AgentStatus,
    pub(super) focused: bool,
    pub(super) rows: Vec<Vec<crate::ui::ResolvedToken>>,
    /// `away 3m` or `stopped 3m` for a ghost.
    pub(super) away: Option<String>,
    /// Its machine is back from being away.
    pub(super) lit: bool,
}

impl AgentRow {
    /// The state the header counts. What was true of a ghost says nothing about now.
    pub(super) fn bar_state(&self) -> Option<super::sidebar_bars::BarState> {
        if self.away.is_some() {
            return None;
        }
        super::sidebar_bars::BarState::of(self.status, self.background)
    }

    /// The state icon. It stands still for a ghost.
    fn icon<'a>(&self, config: &'a ClientShellConfig) -> &'a str {
        let states = &config.state_presentation;
        if self.away.is_some() {
            states.still_icon(self.status, self.background, config.status_indicators)
        } else {
            states.agent_icon(self.status, self.background, self.state_change_seq, config)
        }
    }
}

/// The edge-row item of an agent row; a set `ui.agent_panel_order` decides which
/// hidden urgent state the edge row names.
pub(super) fn agent_edge_item(
    row: &AgentRow,
    config: &ClientShellConfig,
) -> super::sidebar_overflow::EdgeItem {
    if row.away.is_some() {
        let unknown = crate::api::schema::AgentStatus::Unknown;
        return super::sidebar_overflow::EdgeItem {
            stands_for: usize::from(row.presence != Presence::Stopped),
            ..super::sidebar_overflow::item(unknown, row.pin_rank)
        };
    }
    let mut item = super::sidebar_overflow::item(row.status, row.pin_rank);
    item.bar = row.bar_state();
    let order = &config.agent_panel_order;
    if order.is_set() && config.agent_panel_sort == crate::config::AgentPanelSortConfig::Priority {
        item.slot = Some(super::state_presentation::row_rank(
            order,
            row.status,
            row.background,
        ));
    }
    item
}

pub(super) fn render_agent_panel(
    buffer: &mut Buffer,
    area: Rect,
    lists: &Lists<'_>,
    agent_view_label: Option<&str>,
    search: Option<&super::sidebar_search::SidebarSearch>,
    agent_scroll: &mut usize,
    hits: &mut ShellHitMap,
) {
    let config = lists.config;
    let selected = |row: &AgentRow| {
        search.is_some_and(|search| search.selects_pane(&row.endpoint_id, &row.pane_id))
    };
    let panel = agent_rows(lists, search);
    if !render_agent_panel_header(
        buffer,
        area,
        agent_view_label,
        AgentCounts::of(&panel, AgentRow::bar_state),
        config,
        hits,
    ) {
        return;
    }

    let rows = &panel.rows;
    render_agent_list(
        buffer,
        area,
        rows,
        AgentListView {
            lines: &panel.lines,
            empty_message: match search {
                Some(_) => Some(super::sidebar_search::NO_MATCH),
                None => agent_view_label
                    .map(|_| " no matching agents")
                    .or(lists.superspace.map(|_| super::superspaces::NO_AGENTS)),
            },
            reveal: match search {
                Some(search) => rows.iter().position(selected).filter(|_| search.reveals()),
                None => rows
                    .iter()
                    .position(|row| row.focused)
                    .filter(|_| config.follow_agent),
            },
        },
        config,
        agent_scroll,
        hits,
        |row| row.rows.len(),
        |row| agent_edge_item(row, config),
        |row| row.focused || selected(row),
        |buffer, rect, row, hits| {
            render_agent_row(buffer, rect, row, config);
            if search.is_some() {
                super::sidebar_search::mark_agent_result(
                    buffer,
                    rect,
                    selected(row),
                    row.focused,
                    &config.palette,
                );
            }
            if row.presence == Presence::Online && row.pin_rank.is_some() {
                if let Some(marker) = super::pins::marker_rect(rect, 1, config) {
                    hits.pin_markers.push((
                        marker,
                        row.endpoint_id.clone(),
                        crate::api::schema::Method::AgentUnpin(crate::api::schema::AgentTarget {
                            target: row.pane_id.clone(),
                        }),
                    ));
                }
            }
            if !row.presence.looks_online() {
                buffer.set_style(
                    rect,
                    Style::default()
                        .fg(config.palette.overlay0)
                        .add_modifier(Modifier::DIM),
                );
            }
            if lists.shown.is_some() && row.presence != Presence::Stopped {
                hits.agents.push((rect, row.pane_id.clone()));
            } else {
                hits.endpoint_agents
                    .push((rect, row.endpoint_id.clone(), row.pane_id.clone()));
            }
        },
    );
}

/// The agents of the panel by state, the ones the idle line hides too. One that
/// stopped is not among them.
struct AgentCounts {
    total: usize,
    states: super::sidebar_bars::StateCounts,
}

impl AgentCounts {
    fn of<T>(
        panel: &PanelRows<T>,
        state: impl Fn(&T) -> Option<super::sidebar_bars::BarState>,
    ) -> Self {
        let hidden = std::iter::repeat_n(
            Some(super::sidebar_bars::BarState::Idle),
            panel.hidden_idle(),
        );
        Self {
            total: panel.running(),
            states: panel.rows.iter().map(state).chain(hidden).collect(),
        }
    }
}

fn render_agent_panel_header(
    buffer: &mut Buffer,
    area: Rect,
    agent_view_label: Option<&str>,
    counts: AgentCounts,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) -> bool {
    hits.agent_header = Rect::default();
    if area.height == 0 {
        return false;
    }
    let sort_label = agent_view_label.unwrap_or(match config.agent_panel_sort {
        crate::config::AgentPanelSortConfig::Spaces => "grouped",
        crate::config::AgentPanelSortConfig::Priority => "priority",
    });
    // A coloured header draws its own line, so the row above it stays empty.
    if config.color_bars() {
        if area.height < 2 {
            return false;
        }
        let rects = super::sidebar_bars::draw_header(
            buffer,
            Rect::new(area.x, area.y + 1, area.width, area.height - 1),
            ("agents", config.palette.mauve),
            (counts.total, Counted::Agents),
            &counts.states,
            Some(super::sidebar_bars::HeaderEnd {
                text: sort_label,
                style: Style::default().fg(if agent_view_label.is_some() {
                    config.palette.accent
                } else {
                    config.palette.mauve
                }),
                keep: true,
            }),
            config,
        );
        if config.mouse_capture {
            hits.agent_header = rects.name;
        }
        hits.agent_sort_toggle = if config.mouse_capture && agent_view_label.is_none() {
            rects.end
        } else {
            Rect::default()
        };
        return true;
    }
    put_text(
        buffer,
        area.x,
        area.y,
        area.width,
        &"─".repeat(area.width as usize),
        Style::default().fg(config.palette.surface_dim),
    );
    if area.height < 2 {
        return false;
    }
    let label =
        super::sidebar_chrome::header_label(config, "agents", counts.total, Counted::Agents);
    put_text(
        buffer,
        area.x,
        area.y + 1,
        area.width,
        &label,
        super::sidebar_chrome::header_style(config),
    );
    // Held down, the label shows the pane labels (display panes) until release.
    if config.mouse_capture {
        hits.agent_header = Rect::new(
            area.x,
            area.y + 1,
            (display_width(&label) as u16).min(area.width),
            1,
        );
    }
    let sort_width = display_width(sort_label).min(area.width as usize) as u16;
    let sort_rect = Rect::new(
        area.right().saturating_sub(sort_width),
        area.y + 1,
        sort_width,
        1,
    );
    hits.agent_sort_toggle = if config.mouse_capture && agent_view_label.is_none() {
        sort_rect
    } else {
        Rect::default()
    };
    put_text(
        buffer,
        sort_rect.x,
        sort_rect.y,
        sort_rect.width,
        sort_label,
        Style::default()
            .fg(if agent_view_label.is_some() {
                config.palette.accent
            } else {
                config.palette.overlay0
            })
            .add_modifier(Modifier::BOLD),
    );
    true
}

/// What a draw of the agent list depends on besides its rows.
struct AgentListView<'a> {
    lines: &'a [FoldLine],
    empty_message: Option<&'a str>,
    /// The row to scroll into view.
    reveal: Option<usize>,
}

/// One entry of the agent list.
enum PanelEntry<'a, T> {
    Agent(&'a T),
    Line(FoldLine),
}

fn render_agent_list<T>(
    buffer: &mut Buffer,
    area: Rect,
    rows: &[T],
    view: AgentListView<'_>,
    config: &ClientShellConfig,
    agent_scroll: &mut usize,
    hits: &mut ShellHitMap,
    row_lines: impl Fn(&T) -> usize,
    edge_item: impl Fn(&T) -> super::sidebar_overflow::EdgeItem,
    exempt: impl Fn(&T) -> bool,
    mut render_row: impl FnMut(&mut Buffer, Rect, &T, &mut ShellHitMap),
) {
    let body = Rect::new(
        area.x,
        area.y.saturating_add(3),
        area.width,
        area.height.saturating_sub(3),
    );
    hits.agent_body = body;
    let mut entries = rows.iter().map(PanelEntry::Agent).collect::<Vec<_>>();
    for (entry, line) in super::agent_fold::line_entries(view.lines) {
        entries.insert(entry, PanelEntry::Line(line));
    }
    if body.is_empty() || entries.is_empty() {
        *agent_scroll = 0;
        if let Some(message) = view.empty_message.filter(|_| !body.is_empty()) {
            put_text(
                buffer,
                body.x,
                body.y,
                body.width,
                message,
                Style::default()
                    .fg(config.palette.overlay0)
                    .add_modifier(Modifier::DIM),
            );
        }
        return;
    }

    let row_heights = entries
        .iter()
        .map(|entry| match entry {
            PanelEntry::Agent(row) => row_lines(row).max(1).min(u16::MAX as usize) as u16,
            PanelEntry::Line(_) => 1,
        })
        .collect::<Vec<_>>();
    let gaps = entries
        .iter()
        .enumerate()
        .map(|(index, _)| {
            if index + 1 < entries.len() {
                config.agents.row_gap
            } else {
                0
            }
        })
        .collect::<Vec<_>>();
    if let Some(target) = view.reveal {
        *agent_scroll = super::sidebar_overflow::reveal_start(
            &row_heights,
            &gaps,
            body.height,
            *agent_scroll,
            super::agent_fold::entry_of(view.lines, target),
            config.sidebar_overflow.edge_rows(),
        );
    }
    let (metrics, reserve, count) = super::sidebar_overflow::list_metrics(
        &row_heights,
        &gaps,
        body.height,
        *agent_scroll,
        config.sidebar_overflow.edge_rows(),
    );
    hits.agent_max_scroll = metrics.max_offset_from_bottom;
    hits.agent_scroll_metrics = Some(metrics);
    *agent_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    let items = entries
        .iter()
        .map(|entry| match entry {
            PanelEntry::Agent(row) => edge_item(row),
            PanelEntry::Line(line) => {
                use crate::api::schema::AgentStatus;
                // A closed line hides its agents with it. Stopped ones are in no count.
                let (status, bar, stands_for) = match line.kind {
                    Folded::Idle if !line.open => {
                        (AgentStatus::Idle, Some(BarState::Idle), line.count)
                    }
                    Folded::Idle => (AgentStatus::Idle, None, 0),
                    Folded::Stopped => (AgentStatus::Unknown, None, 0),
                };
                super::sidebar_overflow::EdgeItem {
                    bar,
                    stands_for,
                    ..super::sidebar_overflow::item(status, None)
                }
            }
        })
        .collect::<Vec<_>>();
    let mut visible = Vec::new();
    let mut y = body.y + reserve.top;
    let bottom = body.bottom().saturating_sub(reserve.bottom);
    for (index, entry) in entries.iter().enumerate().skip(*agent_scroll).take(count) {
        let height =
            row_heights[index].min(body.height.saturating_sub(reserve.top + reserve.bottom));
        if y.saturating_add(height) > bottom {
            break;
        }
        let rect = Rect::new(body.x, y, content_width, height);
        visible.push(super::sidebar_overflow::VisibleItem {
            index,
            rect,
            exempt: matches!(entry, PanelEntry::Agent(row) if exempt(row)),
        });
        match entry {
            PanelEntry::Agent(row) => render_row(buffer, rect, row, hits),
            PanelEntry::Line(line) => line.draw(buffer, rect, config, hits),
        }
        y = y
            .saturating_add(height)
            .saturating_add(if index + 1 < entries.len() {
                config.agents.row_gap
            } else {
                0
            });
    }

    let plan = super::sidebar_overflow::plan(
        config.sidebar_overflow.fog(),
        &items,
        *agent_scroll,
        &visible,
        Rect::new(body.x, body.y, content_width, body.height),
        reserve,
    );
    super::sidebar_overflow::paint(buffer, &plan, config, hits, true, count);
    if show_scrollbar {
        let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
        hits.agent_scrollbar = track;
        super::scroll::render_list_scrollbar(buffer, track, metrics, &config.palette);
    }
}

/// The rows of the panel, or `search`'s results in its order. A result keeps
/// the jump number of its row in the panel, and has none when the panel leaves
/// it out or its machine is not online. A ghost has none anywhere.
pub(super) fn agent_rows(
    lists: &Lists<'_>,
    search: Option<&super::sidebar_search::SidebarSearch>,
) -> PanelRows<AgentRow> {
    // One list: every `space_icon` slot is kept when any machine has a space with
    // an appearance, so the names stay in one column.
    let reserve_space_icon = lists
        .machines()
        .any(|machine| super::sidebar::has_space_appearance(machine.snapshot));
    let superspace = lists.superspace.filter(|_| search.is_none());
    let superspaces = &lists.config.superspaces;
    let nameless = superspaces.nameless_machine(superspace, lists.endpoints);
    let mut panel = lists.agents().filter_map(|listed| {
        let row = agent_row(
            lists,
            listed.machine,
            &listed.agent.pane_id,
            reserve_space_icon,
            nameless,
        )?;
        Some(AgentRow {
            jump_index: listed.jump_index,
            pin_rank: listed.pin_rank,
            ..row
        })
    });
    let Some(search) = search else {
        return panel;
    };
    let mut listed = panel
        .rows
        .into_iter()
        .map(|row| ((row.endpoint_id.clone(), row.pane_id.clone()), row))
        .collect::<HashMap<_, _>>();
    let unlisted = |endpoint_id: &ClientEndpointId, pane_id: &str| {
        let mut endpoints = lists.endpoints.iter();
        let index = endpoints.position(|endpoint| &endpoint.endpoint_id == endpoint_id)?;
        let running = lists.machine(index);
        let mut machines = running.into_iter().chain(lists.stopped_machine(index));
        machines.find_map(|machine| agent_row(lists, machine, pane_id, reserve_space_icon, None))
    };
    panel.rows = search
        .agents()
        .filter_map(|(endpoint_id, pane_id)| {
            let row = listed.remove(&(endpoint_id.clone(), pane_id.to_owned()));
            let mut row = row.or_else(|| unlisted(endpoint_id, pane_id))?;
            if !row.presence.looks_online() {
                row.jump_index = WorkspaceEntry::UNNUMBERED;
            }
            Some(row)
        })
        .collect();
    panel
}

/// A row without a jump number. `reserve_space_icon`: some space of the list this
/// row is in has an icon or a colour, so a `space_icon` without one draws a dim
/// `·` (fork issues 528 and 536). `nameless`: the machine whose name is left out.
fn agent_row(
    lists: &Lists<'_>,
    machine: Machine<'_>,
    pane_id: &str,
    reserve_space_icon: bool,
    nameless: Option<usize>,
) -> Option<AgentRow> {
    let snapshot = machine.snapshot;
    let config = lists.config;
    let endpoint = &lists.endpoints[machine.index];
    let agent = snapshot
        .agents
        .iter()
        .find(|agent| agent.pane_id == pane_id)?;
    let workspace = snapshot
        .workspaces
        .iter()
        .find(|workspace| workspace.workspace_id == agent.workspace_id)?;
    let tab = snapshot.tabs.iter().find(|tab| tab.tab_id == agent.tab_id);
    let pane = snapshot
        .panes
        .iter()
        .find(|pane| pane.pane_id == agent.pane_id);
    let tab_count = snapshot
        .tabs
        .iter()
        .filter(|candidate| candidate.workspace_id == agent.workspace_id)
        .count();
    let tab_label = tab
        .filter(|tab| tab_count > 1 || tab.custom_label)
        .map(|tab| tab.label.as_str());
    let agent_label = agent
        .display_agent
        .as_deref()
        .or(agent.name.as_deref())
        .or(agent.agent.as_deref())
        .or(agent.title.as_deref());
    let labels = agent
        .state_labels
        .iter()
        .cloned()
        .collect::<HashMap<_, _>>();
    let tokens = agent.tokens.iter().cloned().collect::<HashMap<_, _>>();
    let stopped = (machine.presence == Presence::Stopped).then_some(());
    let stopped = stopped.and_then(|()| endpoint.stopped_rows());
    let state_text = labels
        .get(status_text(agent.agent_status))
        .map(String::as_str)
        .unwrap_or_else(|| sidebar_status_text(agent.agent_status));
    let canonical_agent = agent
        .agent
        .as_deref()
        .and_then(crate::detect::parse_agent_label);
    let rows = crate::ui::sidebar_agent_rows(
        &config.agents,
        crate::ui::AgentTokenContext {
            machine: (lists.shown.is_none() && nameless != Some(machine.index))
                .then_some(endpoint.label.as_str()),
            space_icon: super::sidebar::space_icon(
                snapshot,
                &agent.workspace_id,
                reserve_space_icon,
            ),
            workspace: &workspace.label,
            tab: tab_label,
            pane: agent
                .title
                .as_deref()
                .or_else(|| pane.and_then(|pane| pane.label.as_deref())),
            agent_label,
            terminal_title: agent.terminal_title.as_deref(),
            terminal_title_stripped: agent.terminal_title_stripped.as_deref(),
            canonical_agent,
            tokens: &tokens,
        },
        if stopped.is_some() {
            "stopped"
        } else {
            state_text
        },
    );
    Some(AgentRow {
        todos: snapshot
            .resource_facts
            .as_ref()
            .and_then(|f| f.pane_todos.as_ref())
            .and_then(|facts| facts.get(&agent.pane_id))
            .map(crate::ui::TodoDisplaySummary::from_fact)
            .unwrap_or_default(),
        state_change_seq: agent.state_change_seq,
        background: Background::from_snapshot(snapshot, &agent.pane_id),
        jump_index: WorkspaceEntry::UNNUMBERED,
        pin_rank: None,
        endpoint_id: endpoint.endpoint_id.clone(),
        presence: machine.presence,
        pane_id: agent.pane_id.clone(),
        status: agent.agent_status,
        focused: agent.focused && &endpoint.endpoint_id == lists.active_endpoint_id,
        rows,
        away: match stopped {
            Some(stopped) => stopped.label(&agent.pane_id).map(str::to_owned),
            None => endpoint.away_label().filter(|_| machine.presence.is_away()),
        },
        // In a window on one machine only an agent that had stopped can be back.
        lit: (lists.shown.is_none() || config.ghosts.keeps_stopped())
            && endpoint.lights_agent(&agent.pane_id),
    })
}

fn render_agent_row(buffer: &mut Buffer, rect: Rect, row: &AgentRow, config: &ClientShellConfig) {
    let palette = &config.palette;
    let row_style = if row.focused {
        Style::default().bg(palette.active_row_bg)
    } else {
        Style::default()
    };
    let name_style = if row.focused {
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(palette.subtext0)
            .add_modifier(Modifier::BOLD)
    };
    let status_style = Style::default().fg(config.state_presentation.agent_color(
        row.status,
        row.background,
        palette,
    ));
    let editorial = config.sidebar_style == crate::config::SidebarStyleConfig::Editorial;
    let jump = config
        .show_agent_numbers
        .then(|| crate::config::jump_symbol(row.jump_index))
        .flatten();
    let label = super::sidebar_chrome::number_label(jump, &config.agent_number_prefix);
    let lines = row.rows.len().max(1).min(usize::from(rect.height));
    let away = row
        .away
        .as_deref()
        .filter(|label| super::ghosts::label_fits(label, rect.width))
        .unwrap_or_default();
    let todo_label = match row.todos.open {
        // One line has room for one of them.
        _ if lines == 1 && !away.is_empty() => String::new(),
        0 => String::new(),
        n if n > 99 => "τ 99+".to_owned(),
        n => format!("τ {n}"),
    };
    let todo_color = crate::ui::todo_priority_color(row.todos.priority, palette, config.todo_color);
    let jump_row = usize::from(!todo_label.is_empty());
    let number_color = config.agent_number_color.unwrap_or(palette.overlay0);
    let bar =
        u16::from(config.sidebar_active_border == crate::config::SidebarActiveBorderConfig::Left);
    let secondary = Style::default().fg(palette.overlay0);
    let secondary = if editorial && !row.focused {
        secondary.add_modifier(Modifier::DIM)
    } else {
        secondary
    };
    let icon = (
        row.icon(config),
        if row.lit {
            super::ghosts::lit_mark(palette)
        } else {
            Style::default().fg(config.state_presentation.agent_color(
                row.status,
                row.background,
                palette,
            ))
        },
    );
    let rows = if row.rows.is_empty() {
        vec![vec![crate::ui::ResolvedToken {
            kind: crate::ui::ResolvedTokenKind::StateIcon,
            style: Default::default(),
        }]]
    } else {
        row.rows.clone()
    };
    for (index, tokens) in rows.iter().take(rect.height as usize).enumerate() {
        let indent = bar + if index == 0 { 1 } else { 3 };
        let reserve = if index + 1 == lines && !away.is_empty() {
            super::sidebar_chrome::number_reserve(away, config.sidebar_active_border)
        } else if index == 0 && !todo_label.is_empty() {
            super::sidebar_chrome::number_reserve(&todo_label, config.sidebar_active_border)
        } else if editorial && index == jump_row {
            super::sidebar_chrome::number_reserve(&label, config.sidebar_active_border)
        } else {
            0
        };
        let mut spans = vec![ratatui::text::Span::raw(" ".repeat(usize::from(indent)))];
        spans.extend(crate::ui::resolved_token_spans(
            tokens,
            icon,
            status_style,
            name_style,
            secondary,
            secondary,
            palette,
            rect.width.saturating_sub(indent + reserve) as usize,
        ));
        Paragraph::new(Line::from(spans)).style(row_style).render(
            Rect::new(rect.x, rect.y + index as u16, rect.width, 1),
            buffer,
        );
    }
    if let Some(rank) = row.pin_rank {
        if rect.width > bar {
            buffer.set_stringn(
                rect.x + bar,
                rect.y,
                "↑",
                1,
                Style::default().fg(super::pins::marker_color(rank)),
            );
        }
    }
    if !todo_label.is_empty() {
        super::sidebar_chrome::draw_number(
            buffer,
            rect,
            rect.y,
            &todo_label,
            todo_color,
            config.sidebar_active_border,
        );
        let width = display_width(&todo_label).min(usize::from(u16::MAX)) as u16;
        if rect.width >= width.saturating_add(4) {
            let end = rect.right().saturating_sub(u16::from(
                config.sidebar_active_border == crate::config::SidebarActiveBorderConfig::Right,
            ));
            for x in end - width..end {
                buffer[(x, rect.y)].set_style(Style::default().add_modifier(Modifier::BOLD));
            }
        }
    }
    super::sidebar_chrome::draw_number(
        buffer,
        rect,
        rect.y.saturating_add(lines.saturating_sub(1) as u16),
        away,
        palette.overlay0,
        config.sidebar_active_border,
    );
    if editorial {
        super::sidebar_chrome::draw_number(
            buffer,
            rect,
            rect.y.saturating_add(jump_row as u16),
            &label,
            number_color,
            config.sidebar_active_border,
        );
    } else if let Some(jump) = jump {
        if rect.height > 1 {
            buffer.set_stringn(
                rect.x + bar + 1,
                rect.y + 1,
                jump.to_string(),
                1,
                Style::default().fg(number_color),
            );
        }
    }
    super::sidebar_chrome::draw_active_border(
        buffer,
        rect,
        row.focused,
        config,
        config.agents.row_gap,
    );
}

fn put_text(buffer: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) {
    for (offset, character) in text.chars().take(width as usize).enumerate() {
        if let Some(cell) = buffer.cell_mut((x + offset as u16, y)) {
            cell.set_char(character).set_style(style);
        }
    }
}

fn display_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

fn sidebar_status_text(status: crate::api::schema::AgentStatus) -> &'static str {
    use crate::api::schema::AgentStatus;
    match status {
        AgentStatus::Blocked => "blocked",
        AgentStatus::Done => "done",
        AgentStatus::Working => "working",
        AgentStatus::Idle | AgentStatus::Unknown => "idle",
    }
}
