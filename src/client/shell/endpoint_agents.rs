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
    let rows = agent_rows(endpoints, active_endpoint_id, config, None);
    for (index, row) in rows.into_iter().take(area.height as usize).enumerate() {
        let rect = Rect::new(area.x, area.y + index as u16, area.width, 1);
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
    let rows = agent_rows(endpoints, active_endpoint_id, config, search);
    let selected = |row: &EndpointAgentRow| {
        search.is_some_and(|search| search.selects_pane(&row.endpoint_id, &row.agent.pane_id))
    };
    if !super::agent_sidebar::render_agent_panel_header(
        buffer,
        area,
        agent_view_label,
        rows.iter().map(|row| row.agent.bar_state()),
        config,
        hits,
    ) {
        return;
    }
    super::agent_sidebar::render_agent_list(
        buffer,
        area,
        &rows,
        super::agent_sidebar::AgentListView {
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
        let rows = agent_rows(
            &self.endpoints,
            &self.active_endpoint_id,
            &self.config,
            None,
        );
        let Some(target) = rows
            .iter()
            .position(|row| &row.endpoint_id == endpoint_id && row.agent.pane_id == pane_id)
        else {
            return;
        };
        let heights = rows
            .iter()
            .map(|row| row.agent.rows.len().max(1).min(u16::MAX as usize) as u16)
            .collect::<Vec<_>>();
        let mut gaps = vec![self.config.agents.row_gap; rows.len()];
        if let Some(last) = gaps.last_mut() {
            *last = 0;
        }
        self.agent_scroll = super::sidebar_overflow::reveal_start(
            &heights,
            &gaps,
            body_height,
            self.agent_scroll,
            target,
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
) -> Vec<EndpointAgentRow> {
    // One list across machines: every `space_icon` slot is kept when any of
    // them has a space with an appearance, so the names stay in one column.
    let reserve_space_icon = endpoints.iter().any(|endpoint| {
        endpoint
            .snapshot
            .as_deref()
            .is_some_and(super::sidebar::has_space_appearance)
    });
    let mut rendered_rows = endpoints
        .iter()
        .filter_map(|endpoint| {
            endpoint.snapshot.as_deref().map(|snapshot| {
                snapshot
                    .agents
                    .iter()
                    .filter_map(|agent| {
                        super::agent_sidebar::agent_row(
                            snapshot,
                            &agent.pane_id,
                            config,
                            Some(&endpoint.label),
                            reserve_space_icon,
                        )
                    })
                    .map(|agent| ((endpoint.endpoint_id.clone(), agent.pane_id.clone()), agent))
                    .collect::<Vec<_>>()
            })
        })
        .flatten()
        .collect::<HashMap<_, _>>();

    let mut pin_ranks = HashMap::<ClientEndpointId, usize>::new();
    let listed = super::aggregate_navigation::aggregate_agent_rows(
        endpoints,
        active_endpoint_id,
        config.agent_sort(),
        Some(&config.sort_motion),
    )
    .into_iter()
    .enumerate()
    .filter_map(|(index, row)| {
        let key = (row.endpoint.endpoint_id.clone(), row.agent.pane_id.clone());
        let mut agent = rendered_rows.remove(&key)?;
        agent.jump_index = index;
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
    })
    .collect::<Vec<_>>();
    let Some(search) = search else {
        return listed;
    };
    let mut listed = listed
        .into_iter()
        .map(|row| ((row.endpoint_id.clone(), row.agent.pane_id.clone()), row))
        .collect::<HashMap<_, _>>();
    search
        .agents()
        .filter_map(|(endpoint_id, pane_id)| {
            let key = (endpoint_id.clone(), pane_id.to_owned());
            let mut row = match listed.remove(&key) {
                Some(row) => row,
                None => {
                    let endpoint = endpoints
                        .iter()
                        .find(|endpoint| &endpoint.endpoint_id == endpoint_id)?;
                    let mut agent = rendered_rows.remove(&key)?.unnumbered();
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
        .collect()
}
