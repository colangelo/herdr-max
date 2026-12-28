use super::agent_fold::PanelRows;
use super::render::put_text;
use super::*;

pub(super) fn render_collapsed(
    buffer: &mut Buffer,
    area: Rect,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) {
    let panel = agent_rows(endpoints, active_endpoint_id, config, None);
    if let Some(line) = panel.line.filter(|line| line.at < usize::from(area.height)) {
        let rect = Rect::new(area.x, area.y + line.at as u16, area.width, 1);
        line.draw_narrow(buffer, rect, config, hits);
    }
    let line = panel.line;
    for (index, row) in panel.rows.into_iter().enumerate() {
        let entry = super::agent_fold::entry_of(line, index);
        if entry >= usize::from(area.height) {
            break;
        }
        let rect = Rect::new(area.x, area.y + entry as u16, area.width, 1);
        if row.agent.focused {
            buffer.set_style(rect, Style::default().bg(config.palette.active_row_bg));
        }
        let initial = row.machine_label.chars().next().unwrap_or('?');
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width,
            &format!(
                "{initial}{}",
                config.state_presentation.agent_icon(
                    row.agent.status,
                    row.agent.background,
                    row.agent.state_change_seq,
                    config
                )
            ),
            Style::default()
                .fg(if row.stale {
                    config.palette.overlay0
                } else {
                    config.state_presentation.agent_color(
                        row.agent.status,
                        row.agent.background,
                        &config.palette,
                    )
                })
                .add_modifier(if row.stale {
                    Modifier::DIM
                } else {
                    Modifier::empty()
                }),
        );
        hits.endpoint_agents
            .push((rect, row.endpoint_id, row.agent.pane_id));
    }
}

pub(super) fn render_expanded(
    buffer: &mut Buffer,
    area: Rect,
    agent_view_label: Option<&str>,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    config: &ClientShellConfig,
    search: Option<&super::sidebar_search::SidebarSearch>,
    agent_scroll: &mut usize,
    hits: &mut ShellHitMap,
) {
    let panel = agent_rows(endpoints, active_endpoint_id, config, search);
    let rows = &panel.rows;
    let selected = |row: &EndpointAgentRow| {
        search.is_some_and(|search| search.selects_pane(&row.endpoint_id, &row.agent.pane_id))
    };
    if !super::agent_sidebar::render_agent_panel_header(
        buffer,
        area,
        agent_view_label,
        super::agent_sidebar::AgentCounts::of(&panel, |row| row.agent.bar_state()),
        config,
        hits,
    ) {
        return;
    }
    super::agent_sidebar::render_agent_list(
        buffer,
        area,
        rows,
        super::agent_sidebar::AgentListView {
            idle_line: panel.line,
            empty_message: match search {
                Some(_) => Some(super::sidebar_search::NO_MATCH),
                None => agent_view_label.map(|_| " no matching agents"),
            },
            reveal: match search {
                Some(search) => rows.iter().position(selected).filter(|_| search.reveals()),
                None => rows
                    .iter()
                    .position(|row| row.agent.focused)
                    .filter(|_| config.follow_agent),
            },
        },
        config,
        agent_scroll,
        hits,
        |row| row.agent.rows.len(),
        |row| super::agent_sidebar::agent_edge_item(&row.agent, config),
        |row| row.agent.focused || selected(row),
        |buffer, rect, row, hits| {
            super::agent_sidebar::render_agent_row(buffer, rect, &row.agent, config);
            if search.is_some() {
                super::sidebar_search::mark_agent_result(
                    buffer,
                    rect,
                    selected(row),
                    row.agent.focused,
                    &config.palette,
                );
            }
            if !row.stale && row.agent.pin_rank.is_some() {
                if let Some(marker) = super::pins::marker_rect(rect, 1, config) {
                    hits.pin_markers.push((
                        marker,
                        row.endpoint_id.clone(),
                        crate::api::schema::Method::AgentUnpin(crate::api::schema::AgentTarget {
                            target: row.agent.pane_id.clone(),
                        }),
                    ));
                }
            }
            if row.stale {
                buffer.set_style(
                    rect,
                    Style::default()
                        .fg(config.palette.overlay0)
                        .add_modifier(Modifier::DIM),
                );
            }
            hits.endpoint_agents
                .push((rect, row.endpoint_id.clone(), row.agent.pane_id.clone()));
        },
    );
}

impl ClientShellState {
    pub(super) fn reveal_endpoint_agent(
        &mut self,
        endpoint_id: &ClientEndpointId,
        pane_id: &str,
        body_height: u16,
    ) {
        if body_height == 0 {
            return;
        }
        let panel = agent_rows(
            &self.endpoints,
            &self.active_endpoint_id,
            &self.config,
            None,
        );
        let Some(target) = panel
            .rows
            .iter()
            .position(|row| &row.endpoint_id == endpoint_id && row.agent.pane_id == pane_id)
        else {
            return;
        };
        let mut heights = panel
            .rows
            .iter()
            .map(|row| row.agent.rows.len().max(1).min(u16::MAX as usize) as u16)
            .collect::<Vec<_>>();
        if let Some(line) = panel.line {
            heights.insert(line.at, 1);
        }
        let mut gaps = vec![self.config.agents.row_gap; heights.len()];
        if let Some(last) = gaps.last_mut() {
            *last = 0;
        }
        self.agent_scroll = super::sidebar_overflow::reveal_start(
            &heights,
            &gaps,
            body_height,
            self.agent_scroll,
            panel.entry_of(target),
            self.config.sidebar_overflow.edge_rows(),
        );
    }
}

struct EndpointAgentRow {
    endpoint_id: ClientEndpointId,
    machine_label: String,
    stale: bool,
    agent: super::agent_sidebar::AgentRow,
}

/// The rows of the panel, or `search`'s results in its order. A result keeps
/// the jump number of its row in the panel, and has none when the panel leaves
/// it out or its machine is not online.
fn agent_rows(
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    config: &ClientShellConfig,
    search: Option<&super::sidebar_search::SidebarSearch>,
) -> PanelRows<EndpointAgentRow> {
    // One list across machines: every `space_icon` slot is kept when any of
    // them has a space with an appearance, so the names stay in one column.
    let reserve_space_icon = endpoints.iter().any(|endpoint| {
        endpoint
            .snapshot
            .as_deref()
            .is_some_and(super::sidebar::has_space_appearance)
    });
    let agent_row = |snapshot: &ClientShellSnapshot, machine: &str, pane_id: &str| {
        super::agent_sidebar::agent_row(
            snapshot,
            pane_id,
            config,
            Some(machine),
            reserve_space_icon,
        )
    };

    let sort = config.agent_sort();
    let panel = super::aggregate_navigation::aggregate_agent_panel(
        endpoints,
        active_endpoint_id,
        if search.is_some() {
            sort.unfolded()
        } else {
            sort
        },
        Some(&config.sort_motion),
    );
    // `focus_agent` counts only what it can go to: the agents of a machine that
    // is not online take the numbers after those.
    let online = panel.rows.iter().filter(|row| !row.endpoint.stale());
    let mut stale_indices = online.count()..;
    let mut jump_indices = 0..;
    let mut pin_ranks = HashMap::<ClientEndpointId, usize>::new();
    let mut panel = panel.filter_map(|row| {
        let jump_index = if row.endpoint.stale() {
            stale_indices.next()?
        } else {
            jump_indices.next()?
        };
        let mut agent = agent_row(
            row.endpoint.snapshot,
            row.endpoint.label,
            &row.agent.pane_id,
        )?;
        agent.jump_index = jump_index;
        if super::pins::pane_pin(row.endpoint.snapshot, &agent.pane_id).is_some() {
            let rank = pin_ranks
                .entry(row.endpoint.endpoint_id.clone())
                .or_default();
            agent.pin_rank = Some(*rank);
            *rank += 1;
        }
        agent.focused &= row.endpoint.endpoint_id == active_endpoint_id;
        Some(EndpointAgentRow {
            endpoint_id: row.endpoint.endpoint_id.clone(),
            machine_label: row.endpoint.label.to_owned(),
            stale: row.endpoint.stale(),
            agent,
        })
    });
    let Some(search) = search else {
        return panel;
    };
    let mut listed = panel
        .rows
        .into_iter()
        .map(|row| ((row.endpoint_id.clone(), row.agent.pane_id.clone()), row))
        .collect::<HashMap<_, _>>();
    panel.rows = search
        .agents()
        .filter_map(|(endpoint_id, pane_id)| {
            let key = (endpoint_id.clone(), pane_id.to_owned());
            let mut row = match listed.remove(&key) {
                Some(row) => row,
                None => {
                    let endpoint = endpoints
                        .iter()
                        .find(|endpoint| &endpoint.endpoint_id == endpoint_id)?;
                    let snapshot = endpoint.snapshot.as_deref()?;
                    let mut agent = agent_row(snapshot, &endpoint.label, pane_id)?.unnumbered();
                    agent.focused &= endpoint_id == active_endpoint_id;
                    EndpointAgentRow {
                        endpoint_id: endpoint_id.clone(),
                        machine_label: endpoint.label.clone(),
                        stale: endpoint.status != ClientEndpointStatus::Online,
                        agent,
                    }
                }
            };
            if row.stale {
                row.agent = row.agent.unnumbered();
            }
            Some(row)
        })
        .collect();
    panel
}
