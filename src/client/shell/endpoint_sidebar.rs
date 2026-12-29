use super::endpoints::LOCAL_LABEL;
use super::render::{display_width, put_right_text, put_text, ShellRenderState};
use super::sidebar_chrome::Counted;
use super::superspaces::NO_SPACES;
use super::*;

fn collapsed_groups_for_endpoint<'a>(
    state: &'a ShellRenderState<'_>,
    endpoint_id: &ClientEndpointId,
) -> Option<&'a HashSet<String>> {
    // Search results are flat: a collapsed group stands for itself.
    if state.filter().is_some() {
        None
    } else if endpoint_id.is_local() {
        Some(state.collapsed_groups)
    } else {
        state.remote_collapsed_groups.get(endpoint_id)
    }
}

/// One row of the sidebar's spaces list: a machine's status row, or a space.
#[derive(Clone, Copy)]
enum Row {
    Endpoint(usize),
    Workspace {
        endpoint: usize,
        entry: WorkspaceEntry,
    },
}

/// The rows of the spaces list in drawn order. Per host, each machine's row is
/// followed by its spaces. Merged, the online spaces come first as one list and
/// a status row follows for each machine that is not online, with its cached
/// spaces under it (fork issue 420).
fn sidebar_rows(state: &ShellRenderState<'_>, config: &ClientShellConfig) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(search) = state.filter() {
        rows.extend(search.spaces().iter().map(|space| Row::Workspace {
            endpoint: space.endpoint,
            entry: space.entry,
        }));
        return rows;
    }
    for list in state.lists(None, config).spaces() {
        if let Some(machine) = list.machine {
            rows.push(Row::Endpoint(machine));
            let id = &state.endpoints[machine].endpoint_id;
            if state.collapsed_endpoints.contains(id) {
                continue;
            }
        }
        rows.extend(list.rows().into_iter().map(|row| Row::Workspace {
            endpoint: row.machine.index,
            entry: row.entry,
        }));
    }
    rows
}

pub(super) fn render_collapsed(
    buffer: &mut Buffer,
    area: Rect,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    super::render::render_sidebar_background(buffer, area, palette);
    let lists_area = state.render_narrow_superspace(buffer, area, config, hits);
    let (workspace_area, divider_y, detail_area) =
        super::sidebar::collapsed_sidebar_sections(lists_area);
    let rows = sidebar_rows(state, config);
    let lists = state.lists(None, config);
    let merged = lists.merged();
    let mut selected_row = None;
    let reveal = std::mem::take(state.reveal_navigation_workspace);
    if reveal {
        if let Some(target) = state.selected_workspace_id {
            selected_row = rows.iter().position(|row| match row {
                Row::Workspace { endpoint, entry } => {
                    let endpoint = &state.endpoints[*endpoint];
                    endpoint
                        .listed_snapshot()
                        .and_then(|snapshot| snapshot.workspaces.get(entry.index))
                        .is_some_and(|workspace| {
                            target.matches(&endpoint.endpoint_id, &workspace.workspace_id)
                        })
                }
                Row::Endpoint(_) => false,
            });
        }
    }
    let total_rows = rows.len();
    let height = usize::from(workspace_area.height);
    let max_scroll = total_rows.saturating_sub(height);
    *state.workspace_scroll = (*state.workspace_scroll).min(max_scroll);
    if let Some(row) = selected_row {
        if row < *state.workspace_scroll {
            *state.workspace_scroll = row;
        } else if row >= state.workspace_scroll.saturating_add(height) {
            *state.workspace_scroll = row.saturating_add(1).saturating_sub(height).min(max_scroll);
        }
    }
    hits.workspace_max_scroll = max_scroll;
    let mut skip = *state.workspace_scroll;
    let mut y = workspace_area.y;
    for row in &rows {
        if y >= workspace_area.bottom() {
            break;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let rect = Rect::new(workspace_area.x, y, workspace_area.width, 1);
        match *row {
            Row::Endpoint(index) => {
                let endpoint = &state.endpoints[index];
                let active = &endpoint.endpoint_id == state.active_endpoint_id;
                let collapsed = state.collapsed_endpoints.contains(&endpoint.endpoint_id);
                if active && collapsed {
                    buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
                }
                let label = if endpoint.endpoint_id.is_local() {
                    "L".to_owned()
                } else {
                    (index + 1).to_string()
                };
                let marker = if collapsed { "▸" } else { "▾" };
                put_text(
                    buffer,
                    rect.x,
                    rect.y,
                    rect.width.saturating_sub(1),
                    &format!("{marker}{label}"),
                    Style::default().fg(if endpoint.presence().looks_online() {
                        palette.text
                    } else {
                        palette.overlay0
                    }),
                );
                let mut status_badge = Rect::default();
                if !endpoint.endpoint_id.is_local() {
                    let (glyph, _, color) =
                        endpoint_status_presentation(endpoint.shown_status(), palette);
                    let width = display_width(glyph).min(rect.width);
                    status_badge = Rect::new(rect.right().saturating_sub(width), rect.y, width, 1);
                    put_right_text(
                        buffer,
                        rect,
                        rect.y,
                        glyph,
                        state.machine_diagnostics.badge_style(
                            endpoint,
                            palette,
                            Style::default().fg(color),
                        ),
                    );
                }
                hits.machines.push(MachineHit {
                    rect,
                    status_badge,
                    collapse_toggle: Rect::new(rect.x, rect.y, u16::from(rect.width > 1), 1),
                    endpoint_id: endpoint.endpoint_id.clone(),
                });
            }
            Row::Workspace { endpoint, entry } => {
                let endpoint = &state.endpoints[endpoint];
                let Some(snapshot) = endpoint.listed_snapshot() else {
                    continue;
                };
                let workspace = &snapshot.workspaces[entry.index];
                let active = &endpoint.endpoint_id == state.active_endpoint_id;
                let focused = active && workspace.focused;
                let selected = state.selected_workspace_id.is_some_and(|target| {
                    target.matches(&endpoint.endpoint_id, &workspace.workspace_id)
                });
                let selection_background = if palette.selection_bg == ratatui::style::Color::Reset {
                    palette.active_row_bg
                } else {
                    palette.selection_bg
                };
                if selected {
                    buffer.set_style(rect, Style::default().bg(selection_background));
                } else if focused {
                    buffer.set_style(
                        rect,
                        Style::default().bg(super::sidebar::workspace_active_background(
                            palette,
                            state.selected_workspace_id.is_some(),
                        )),
                    );
                }
                let stale = !endpoint.presence().looks_online();
                let turns = !stale
                    && super::sidebar::space_icon_turns(
                        snapshot,
                        workspace,
                        workspace.agent_status,
                        &std::collections::HashSet::new(),
                    );
                hits.space_icon_turns |= turns;
                // Merged rows lead with the machine's initial where per-host
                // rows have a space: {initial}{jump}{icon}.
                let lead = if merged {
                    endpoint
                        .label
                        .chars()
                        .next()
                        .map_or_else(|| " ".to_owned(), |initial| initial.to_string())
                } else {
                    " ".to_owned()
                };
                let number = format!(
                    "{lead}{}",
                    config
                        .keybinds
                        .keybinds
                        .workspace_jump_symbol(entry.visible_index)
                        .unwrap_or(' ')
                );
                let number_width = super::render::display_width(&number).min(rect.width);
                let dim = if stale {
                    Modifier::DIM
                } else {
                    Modifier::empty()
                };
                put_text(
                    buffer,
                    rect.x,
                    rect.y,
                    number_width,
                    &number,
                    Style::default()
                        .fg(if focused && !stale {
                            palette.text
                        } else {
                            palette.overlay0
                        })
                        .add_modifier(dim),
                );
                put_text(
                    buffer,
                    rect.x.saturating_add(number_width),
                    rect.y,
                    rect.width.saturating_sub(number_width),
                    config.space_state_icon(workspace.agent_status, turns),
                    Style::default()
                        .fg(if stale {
                            palette.overlay0
                        } else {
                            config.state_color(workspace.agent_status)
                        })
                        .add_modifier(dim),
                );
                if endpoint.lights_space(&workspace.workspace_id) {
                    let icon = Rect::new(rect.x.saturating_add(number_width), rect.y, 1, 1);
                    buffer.set_style(icon.intersection(rect), super::ghosts::lit_mark(palette));
                }
                hits.workspaces.push(WorkspaceHit {
                    rect,
                    endpoint_id: endpoint.endpoint_id.clone(),
                    workspace_id: workspace.workspace_id.clone(),
                    indented: false,
                    group_toggle: None,
                });
            }
        }
        y = y.saturating_add(1);
    }
    if let Some(divider_y) = divider_y {
        put_text(
            buffer,
            workspace_area.x,
            divider_y,
            workspace_area.width,
            &"─".repeat(workspace_area.width as usize),
            Style::default().fg(palette.surface_dim),
        );
    }
    super::endpoint_agents::render_collapsed(buffer, detail_area, &lists, hits);
    hits.sidebar_toggle = if area.is_empty() || workspace_area.width == 0 {
        Rect::default()
    } else {
        Rect::new(
            workspace_area.x + workspace_area.width / 2,
            area.bottom().saturating_sub(1),
            1,
            1,
        )
    };
    put_text(
        buffer,
        hits.sidebar_toggle.x,
        hits.sidebar_toggle.y,
        hits.sidebar_toggle.width,
        "»",
        Style::default().fg(palette.overlay0),
    );
}

pub(super) fn render_expanded(
    buffer: &mut Buffer,
    area: Rect,
    active_snapshot: Option<&ClientShellSnapshot>,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    super::render::render_sidebar_background(buffer, area, palette);
    hits.sidebar_divider = if area.is_empty() {
        Rect::default()
    } else {
        Rect::new(area.right().saturating_sub(1), area.y, 1, area.height)
    };
    let search = state.filter();
    let (search_row, lists) = super::sidebar_search::split_sidebar(area, state.search_row);
    hits.sidebar_search = search_row;
    super::sidebar_search::render_field(buffer, search_row, state.search, palette);
    let lists = state.render_superspaces(buffer, lists, config, hits);
    let (workspace_area, detail_area) =
        crate::ui::expanded_sidebar_sections(lists, state.sidebar_section_split);
    hits.sidebar_section_divider =
        crate::ui::sidebar_section_divider_rect(lists, state.sidebar_section_split);
    // Results are one list across the machines, under either grouping.
    let merged =
        (search.is_some() && state.endpoints.len() > 1) || state.lists(None, config).merged();
    // A search lists every machine.
    let superspace = state.superspace().filter(|_| search.is_none());
    let superspaces = &config.superspaces;
    let nameless = superspaces.nameless_machine(superspace, state.endpoints);
    let machine_name = |index: usize| {
        let named = merged && nameless != Some(index);
        named.then(|| state.endpoints[index].label.as_str())
    };
    let rows = sidebar_rows(state, config);
    let machines = rows.iter().filter(|row| matches!(row, Row::Endpoint(_)));
    let machines = machines.count();
    let (header, header_count) = if let Some(search) = search {
        ("spaces", search.spaces().len())
    } else if state.superspace().is_some() {
        // The rows are what the superspace holds.
        if merged {
            let spaces = state.lists(None, config).space_count(None);
            ("spaces", spaces)
        } else {
            ("machines", machines)
        }
    } else if merged {
        let snapshots = state.endpoints.iter();
        let snapshots = snapshots.filter_map(|endpoint| endpoint.listed_snapshot());
        let spaces = snapshots.map(|snapshot| snapshot.workspaces.len());
        ("spaces", spaces.sum())
    } else {
        ("machines", state.endpoints.len())
    };
    if !config.color_bars() {
        put_text(
            buffer,
            workspace_area.x,
            workspace_area.y,
            workspace_area.width,
            &super::sidebar_chrome::header_label(config, header, header_count, Counted::Others),
            super::sidebar_chrome::header_style(config),
        );
    }

    let empty_collapsed_groups = HashSet::new();
    // The merged list is one list: a space without an icon draws a dim
    // `·` when any machine's space has one. Per machine, each list decides
    // for itself (fork issue 528).
    let any_space_appearance = merged
        && state.endpoints.iter().any(|endpoint| {
            endpoint
                .listed_snapshot()
                .is_some_and(super::sidebar::has_space_appearance)
        });
    let reserve_space_icon = |snapshot: &crate::protocol::ClientShellSnapshot| {
        any_space_appearance || super::sidebar::has_space_appearance(snapshot)
    };
    let body = Rect::new(
        workspace_area.x,
        workspace_area.y.saturating_add(WORKSPACE_HEADER_ROWS),
        workspace_area.width,
        workspace_area
            .height
            .saturating_sub(WORKSPACE_HEADER_ROWS + 1),
    );
    hits.workspace_body = body;
    let row_heights = rows
        .iter()
        .map(|row| match row {
            Row::Endpoint(_) => 1,
            Row::Workspace {
                endpoint: index,
                entry,
            } => {
                let endpoint = &state.endpoints[*index];
                let collapsed_groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                    .unwrap_or(&empty_collapsed_groups);
                endpoint
                    .listed_snapshot()
                    .and_then(|snapshot| {
                        let workspace = snapshot.workspaces.get(entry.index)?;
                        Some(
                            super::sidebar::workspace_rows(
                                snapshot,
                                workspace,
                                super::sidebar::displayed_workspace_status(
                                    snapshot,
                                    workspace,
                                    collapsed_groups,
                                ),
                                entry.indented,
                                machine_name(*index),
                                reserve_space_icon(snapshot),
                                &config.spaces,
                            )
                            .len()
                            .max(1)
                            .min(u16::MAX as usize) as u16,
                        )
                    })
                    .unwrap_or(1)
            }
        })
        .collect::<Vec<_>>();
    let gaps = rows
        .iter()
        .enumerate()
        .map(|(index, row)| match (row, rows.get(index + 1)) {
            (
                Row::Workspace { endpoint, .. },
                Some(Row::Workspace {
                    endpoint: next_endpoint,
                    entry,
                }),
            ) if merged || endpoint == next_endpoint => {
                u16::from(!entry.indented) * config.spaces.row_gap
            }
            _ => 0,
        })
        .collect::<Vec<_>>();
    let reveal_navigation = match search {
        Some(search) => search.reveals(),
        None => !body.is_empty() && std::mem::take(state.reveal_navigation_workspace),
    };
    let reveal_focus =
        search.is_none() && !body.is_empty() && std::mem::take(state.reveal_focused_workspace);
    if reveal_navigation || reveal_focus {
        let selected_row = rows.iter().position(|row| match row {
            Row::Workspace { endpoint, entry } => {
                let endpoint = &state.endpoints[*endpoint];
                endpoint
                    .listed_snapshot()
                    .and_then(|snapshot| snapshot.workspaces.get(entry.index))
                    .is_some_and(|workspace| {
                        if reveal_navigation {
                            state.selects_space(&endpoint.endpoint_id, &workspace.workspace_id)
                        } else {
                            &endpoint.endpoint_id == state.active_endpoint_id
                                && active_snapshot.is_some_and(|snapshot| {
                                    snapshot.focused_workspace_id.as_deref()
                                        == Some(workspace.workspace_id.as_str())
                                })
                        }
                    })
            }
            Row::Endpoint(_) => false,
        });
        if let Some(selected_row) = selected_row {
            *state.workspace_scroll = super::sidebar_overflow::reveal_start(
                &row_heights,
                &gaps,
                body.height,
                *state.workspace_scroll,
                selected_row,
                config.sidebar_overflow.edge_rows(),
            );
        }
    }
    let (metrics, reserve, count) = super::sidebar_overflow::list_metrics(
        &row_heights,
        &gaps,
        body.height,
        *state.workspace_scroll,
        config.sidebar_overflow.edge_rows(),
    );
    hits.workspace_max_scroll = metrics.max_offset_from_bottom;
    hits.workspace_scroll_metrics = Some(metrics);
    *state.workspace_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    // By endpoint index; empty for a plain sidebar.
    let bar_states = state
        .endpoints
        .iter()
        .filter(|_| config.color_bars())
        .map(|endpoint| {
            endpoint.listed_snapshot().map(|snapshot| {
                super::sidebar_bars::SpaceBarStates::new(
                    snapshot,
                    collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                        .unwrap_or(&empty_collapsed_groups),
                )
            })
        })
        .collect::<Vec<_>>();
    let items = rows
        .iter()
        .map(|row| match row {
            // A closed machine hides its spaces with it.
            Row::Endpoint(index) => {
                let endpoint = &state.endpoints[*index];
                let closed = state.collapsed_endpoints.contains(&endpoint.endpoint_id);
                let spaces = endpoint_space_count(state, config, *index);
                super::sidebar_overflow::EdgeItem {
                    stands_for: spaces.filter(|_| closed).unwrap_or(0),
                    ..super::sidebar_overflow::item(crate::api::schema::AgentStatus::Unknown, None)
                }
            }
            Row::Workspace { endpoint, entry } => state.endpoints[*endpoint]
                .listed_snapshot()
                .map(|snapshot| {
                    let workspace = &snapshot.workspaces[entry.index];
                    if state.endpoints[*endpoint].presence().is_away() {
                        let unknown = crate::api::schema::AgentStatus::Unknown;
                        return super::sidebar_overflow::item(unknown, entry.pin_rank);
                    }
                    let mut item =
                        super::sidebar_overflow::item(workspace.agent_status, entry.pin_rank);
                    item.bar = bar_states
                        .get(*endpoint)
                        .and_then(Option::as_ref)
                        .and_then(|states| states.of(workspace));
                    item
                })
                .unwrap_or_else(|| {
                    super::sidebar_overflow::item(crate::api::schema::AgentStatus::Unknown, None)
                }),
        })
        .collect::<Vec<_>>();
    if config.color_bars() {
        super::sidebar_bars::draw_header(
            buffer,
            workspace_area,
            (header, palette.accent),
            (header_count, Counted::Others),
            &items.iter().map(|item| item.bar).collect(),
            None,
            config,
        );
    }
    if search.is_some() && rows.is_empty() {
        super::sidebar_search::render_no_match(buffer, body, palette);
    } else if rows.is_empty() && state.superspace().is_some() {
        super::sidebar_search::render_empty(buffer, body, NO_SPACES, palette);
    }
    // A space row is nested only under a machine's row. In the merged list the
    // online spaces come before the first one, so they start at the list edge
    // (fork issue 536). Read from every row: that one may be scrolled away.
    let first_machine_row = rows.iter().position(|row| matches!(row, Row::Endpoint(_)));
    let mut visible = Vec::new();
    let mut y = body.y + reserve.top;
    let bottom = body.bottom().saturating_sub(reserve.bottom);
    for (row_index, row) in rows
        .iter()
        .enumerate()
        .skip(*state.workspace_scroll)
        .take(count)
    {
        match row {
            Row::Endpoint(index) => {
                if y >= bottom {
                    break;
                }
                let endpoint = &state.endpoints[*index];
                let rect = Rect::new(body.x, y, content_width, 1);
                visible.push(super::sidebar_overflow::VisibleItem {
                    index: row_index,
                    rect,
                    exempt: &state.endpoints[*index].endpoint_id == state.active_endpoint_id,
                });
                let collapsed = state.collapsed_endpoints.contains(&endpoint.endpoint_id);
                let marker = if collapsed { "▸" } else { "▾" };
                let spaces = endpoint_space_count(state, config, *index);
                let status_badge = render_endpoint_row(
                    buffer,
                    rect,
                    &endpoint_row_label(marker, endpoint, spaces),
                    endpoint,
                    collapsed && &endpoint.endpoint_id == state.active_endpoint_id,
                    state.machine_diagnostics,
                    palette,
                );
                hits.machines.push(MachineHit {
                    rect,
                    status_badge,
                    collapse_toggle: Rect::new(
                        rect.x.saturating_add(1),
                        rect.y,
                        u16::from(rect.width > 1),
                        1,
                    ),
                    endpoint_id: endpoint.endpoint_id.clone(),
                });
                y = y
                    .saturating_add(1)
                    .saturating_add(gaps.get(row_index).copied().unwrap_or(0));
            }
            Row::Workspace {
                endpoint: index,
                entry,
            } => {
                let endpoint = &state.endpoints[*index];
                let Some(snapshot) = endpoint.listed_snapshot() else {
                    continue;
                };
                let Some(workspace) = snapshot.workspaces.get(entry.index) else {
                    continue;
                };
                let collapsed_groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                    .unwrap_or(&empty_collapsed_groups);
                let status = super::sidebar::displayed_workspace_status(
                    snapshot,
                    workspace,
                    collapsed_groups,
                );
                let tokens = super::sidebar::workspace_rows(
                    snapshot,
                    workspace,
                    status,
                    entry.indented,
                    machine_name(*index),
                    reserve_space_icon(snapshot),
                    &config.spaces,
                );
                let height = (tokens.len().max(1).min(u16::MAX as usize) as u16)
                    .min(body.height.saturating_sub(reserve.top + reserve.bottom));
                if y.saturating_add(height) > bottom {
                    break;
                }
                let rect = Rect::new(body.x, y, content_width, height);
                let nesting = if first_machine_row.is_some_and(|first| first < row_index) {
                    2
                } else {
                    0
                };
                let content = Rect::new(
                    rect.x.saturating_add(nesting),
                    rect.y,
                    rect.width.saturating_sub(nesting),
                    rect.height,
                );
                let endpoint_active = &endpoint.endpoint_id == state.active_endpoint_id;
                let selected = state.selects_space(&endpoint.endpoint_id, &workspace.workspace_id);
                visible.push(super::sidebar_overflow::VisibleItem {
                    index: row_index,
                    rect,
                    exempt: selected || (endpoint_active && workspace.focused),
                });
                // Cached spaces of a machine that is not online stand still.
                let presence = endpoint.presence();
                let turns = presence.looks_online()
                    && super::sidebar::space_icon_turns(
                        snapshot,
                        workspace,
                        status,
                        collapsed_groups,
                    );
                hits.space_icon_turns |= turns;
                // Under the row of its machine, that row says it.
                let away = (first_machine_row.is_none_or(|first| first > row_index))
                    .then(|| endpoint.away_label())
                    .flatten();
                super::sidebar::render_workspace_rows(
                    buffer,
                    content,
                    super::sidebar::SpaceRowState {
                        lit: endpoint.lights_space(&workspace.workspace_id),
                        away: away.as_deref(),
                        ..super::sidebar::SpaceRowState::new(status, turns)
                    },
                    config,
                    entry,
                    tokens,
                    endpoint_active && workspace.focused,
                    selected,
                    state.spaces_have_cursor(),
                    false,
                    palette,
                );
                if !presence.looks_online() {
                    buffer.set_style(
                        rect,
                        Style::default()
                            .fg(palette.overlay0)
                            .add_modifier(Modifier::DIM),
                    );
                }
                let group_toggle = if search.is_some() {
                    None
                } else {
                    super::sidebar::render_parent_group_toggle(
                        buffer,
                        content,
                        snapshot,
                        entry.index,
                        collapsed_groups,
                        config,
                    )
                };
                if let Some(marker) = super::pins::workspace_marker(content, entry, config) {
                    hits.pin_markers.push((
                        marker,
                        endpoint.endpoint_id.clone(),
                        crate::api::schema::Method::WorkspaceUnpin(
                            crate::api::schema::WorkspaceTarget {
                                workspace_id: workspace.workspace_id.clone(),
                            },
                        ),
                    ));
                }
                hits.workspaces.push(WorkspaceHit {
                    rect,
                    endpoint_id: endpoint.endpoint_id.clone(),
                    workspace_id: workspace.workspace_id.clone(),
                    indented: entry.indented,
                    group_toggle,
                });
                y = y
                    .saturating_add(height)
                    .saturating_add(gaps.get(row_index).copied().unwrap_or(0));
            }
        }
    }
    let plan = super::sidebar_overflow::plan(
        config.sidebar_overflow.fog(),
        &items,
        *state.workspace_scroll,
        &visible,
        Rect::new(body.x, body.y, content_width, body.height),
        reserve,
    );
    super::sidebar_overflow::paint(buffer, &plan, config, hits, false, count);
    if show_scrollbar {
        let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
        hits.workspace_scrollbar = track;
        super::scroll::render_list_scrollbar(buffer, track, metrics, palette);
    }

    let footer_y = workspace_area.bottom().saturating_sub(1);
    if config.mouse_capture && config.color_bars() {
        super::sidebar_bars::draw_footer(
            buffer,
            workspace_area,
            hits.sidebar_section_divider,
            Some(active_endpoint_label(state)),
            active_snapshot.is_some_and(super::global_menu::global_menu_attention),
            config,
            hits,
        );
    } else if config.mouse_capture {
        let label = format!(" new · {}", active_endpoint_label(state));
        hits.new_workspace = Rect::new(
            workspace_area.x,
            footer_y,
            display_width(&label).min(workspace_area.width),
            u16::from(workspace_area.height > 0),
        );
        put_text(
            buffer,
            workspace_area.x,
            footer_y,
            workspace_area.width,
            &label,
            Style::default().fg(palette.overlay0),
        );
        let attention = active_snapshot.is_some_and(super::global_menu::global_menu_attention);
        let width = if attention { 8 } else { 6 }.min(workspace_area.width);
        hits.global_launcher = Rect::new(
            workspace_area.right().saturating_sub(width),
            footer_y,
            width,
            1,
        );
        put_right_text(
            buffer,
            workspace_area,
            footer_y,
            if attention { "● menu" } else { "menu" },
            Style::default().fg(if attention {
                palette.accent
            } else {
                palette.overlay0
            }),
        );
    }
    super::agent_sidebar::render_agent_panel(
        buffer,
        detail_area,
        &state.lists(None, config),
        active_snapshot.and_then(|snapshot| snapshot.agent_view_label.as_deref()),
        search,
        state.agent_scroll,
        hits,
    );
    hits.sidebar_toggle = Rect::new(
        area.right().saturating_sub(2),
        area.bottom().saturating_sub(1),
        u16::from(area.width > 1),
        u16::from(area.height > 0),
    );
    put_text(
        buffer,
        hits.sidebar_toggle.x,
        hits.sidebar_toggle.y,
        hits.sidebar_toggle.width,
        "«",
        super::sidebar_bars::collapse_style(config),
    );
}

fn active_endpoint_label<'a>(state: &'a ShellRenderState<'_>) -> &'a str {
    state
        .endpoints
        .iter()
        .find(|endpoint| &endpoint.endpoint_id == state.active_endpoint_id)
        .map_or(LOCAL_LABEL, |endpoint| {
            endpoint.local_host().unwrap_or(&endpoint.label)
        })
}

/// How many spaces a machine has, once it has sent a snapshot. With a superspace
/// chosen: how many of them its row has under it.
fn endpoint_space_count(
    state: &ShellRenderState<'_>,
    config: &ClientShellConfig,
    index: usize,
) -> Option<usize> {
    let snapshot = state.endpoints[index].listed_snapshot()?;
    Some(match state.superspace() {
        Some(_) => state.lists(None, config).space_count(Some(index)),
        None => snapshot.workspaces.len(),
    })
}

/// A machine row's text: its name and, once it has sent a snapshot, how many
/// spaces it has, `▾ Local (13)` (fork issue 259).
fn endpoint_row_label(
    marker: &str,
    endpoint: &ClientShellEndpoint,
    count: Option<usize>,
) -> String {
    let Some(count) = count else {
        return format!(" {marker} {}", endpoint.label);
    };
    format!(
        " {marker} {} {}",
        endpoint.label,
        Counted::Others.label(count)
    )
}

fn render_endpoint_row(
    buffer: &mut Buffer,
    rect: Rect,
    label: &str,
    endpoint: &ClientShellEndpoint,
    highlighted: bool,
    auth: &super::machine_diagnostics::MachineDiagnostics,
    palette: &Palette,
) -> Rect {
    if highlighted {
        buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
    }
    let presence = endpoint.presence();
    let held = presence == super::ghosts::Presence::Held;
    let (glyph, state, color) = endpoint_status_presentation(endpoint.shown_status(), palette);
    let signal = if !held && auth.required_for(endpoint) {
        "! auth".to_owned()
    } else if !held && endpoint.status == ClientEndpointStatus::Attention {
        "! error".to_owned()
    } else if let Some(away) = endpoint.away_label() {
        format!("{glyph} {away}")
    } else if endpoint.endpoint_id.is_local() {
        String::new()
    } else if presence.looks_online() {
        glyph.to_owned()
    } else {
        format!("{glyph} {state}")
    };
    let signal_width = display_width(&signal).min(rect.width);
    put_text(
        buffer,
        rect.x,
        rect.y,
        rect.width.saturating_sub(signal_width.saturating_add(1)),
        label,
        Style::default()
            .fg(
                if matches!(endpoint.status, ClientEndpointStatus::Disabled) {
                    palette.overlay0
                } else {
                    palette.text
                },
            )
            .add_modifier(Modifier::BOLD),
    );
    put_right_text(
        buffer,
        rect,
        rect.y,
        &signal,
        auth.badge_style(endpoint, palette, Style::default().fg(color)),
    );
    Rect::new(
        rect.right().saturating_sub(signal_width),
        rect.y,
        signal_width,
        1,
    )
}
