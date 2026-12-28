use super::state_presentation::Background;
use super::*;
use ratatui::{
    text::Line,
    widgets::{Paragraph, Widget},
};

pub(in crate::client::shell) fn workspace_selection_background(
    palette: &Palette,
) -> ratatui::style::Color {
    if palette.selection_bg == ratatui::style::Color::Reset {
        palette.active_row_bg
    } else {
        palette.selection_bg
    }
}

pub(in crate::client::shell) fn workspace_active_background(
    palette: &Palette,
    navigating: bool,
) -> ratatui::style::Color {
    // The fallback cursor shares the active-row color; only fill the cursor while navigating.
    if navigating && palette.selection_bg == ratatui::style::Color::Reset {
        palette.sidebar_bg
    } else {
        palette.active_row_bg
    }
}

pub(in crate::client::shell) fn collapsed_sidebar_sections(
    area: Rect,
) -> (Rect, Option<u16>, Rect) {
    let content = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height);
    if content.is_empty() {
        return (Rect::default(), None, Rect::default());
    }
    if content.height < 7 {
        return (content, None, Rect::default());
    }
    let workspace_height = content.height.div_ceil(2);
    let divider_y = content.y + workspace_height;
    let detail_height = content.height.saturating_sub(workspace_height + 1);
    (
        Rect::new(content.x, content.y, content.width, workspace_height),
        Some(divider_y),
        Rect::new(content.x, divider_y + 1, content.width, detail_height),
    )
}

pub(crate) fn render_collapsed_sidebar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    selected_workspace_id: Option<&str>,
    collapsed_groups: &HashSet<String>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    let bar =
        u16::from(config.sidebar_active_border == crate::config::SidebarActiveBorderConfig::Left);
    let selection_background = workspace_selection_background(palette);
    let active_background = workspace_active_background(palette, selected_workspace_id.is_some());
    render_sidebar_background(buffer, area, palette);
    let (workspace_area, divider_y, detail_area) = collapsed_sidebar_sections(area);
    let entries = workspace_entries(snapshot, collapsed_groups, Some(&config.sort_motion));
    for (index, entry) in entries
        .iter()
        .take(workspace_area.height as usize)
        .enumerate()
    {
        let workspace = &snapshot.workspaces[entry.index];
        let rect = Rect::new(
            workspace_area.x,
            workspace_area.y + index as u16,
            workspace_area.width,
            1,
        );
        let selected = selected_workspace_id == Some(workspace.workspace_id.as_str());
        if selected {
            buffer.set_style(rect, Style::default().bg(selection_background));
        } else if workspace.focused {
            buffer.set_style(rect, Style::default().bg(active_background));
        }
        let number_style = if selected {
            Style::default()
                .fg(palette.overlay1)
                .bg(selection_background)
        } else if workspace.focused {
            Style::default().fg(palette.text).bg(active_background)
        } else {
            Style::default().fg(palette.overlay0)
        };
        put_text(
            buffer,
            rect.x.saturating_add(bar),
            rect.y,
            rect.width.saturating_sub(bar).min(2),
            &format!(
                "{:<2}",
                config
                    .keybinds
                    .keybinds
                    .workspace_jump_symbol(index)
                    .unwrap_or(' ')
            ),
            number_style.fg(config
                .workspace_number_color
                .unwrap_or(number_style.fg.unwrap_or(palette.overlay0))),
        );
        let status = workspace.agent_status;
        let turns = space_icon_turns(snapshot, workspace, status, &HashSet::new());
        hits.space_icon_turns |= turns;
        put_text(
            buffer,
            rect.x.saturating_add(bar + 2),
            rect.y,
            rect.width.saturating_sub(bar + 2),
            config.space_state_icon(status, turns),
            Style::default().fg(config.state_color(status)),
        );
        super::sidebar_chrome::draw_active_border(buffer, rect, workspace.focused, config, 0);
        hits.workspaces.push(WorkspaceHit {
            rect,
            endpoint_id: ClientEndpointId::Local,
            workspace_id: workspace.workspace_id.clone(),
            indented: false,
            group_toggle: None,
        });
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

    let detail_content = Rect::new(
        detail_area.x,
        detail_area.y,
        detail_area.width,
        detail_area.height.saturating_sub(1),
    );
    let panel = super::panel_agent_ids(snapshot, config.agent_sort(), Some(&config.sort_motion));
    let line = panel.line;
    if let Some(line) = line.filter(|line| line.at < usize::from(detail_content.height)) {
        let rect = Rect::new(
            detail_content.x,
            detail_content.y + line.at as u16,
            detail_content.width,
            1,
        );
        line.draw_narrow(buffer, rect, config, hits);
    }
    for (index, pane_id) in panel.rows.into_iter().enumerate() {
        let entry = super::super::agent_fold::entry_of(line, index);
        if entry >= usize::from(detail_content.height) {
            break;
        }
        let Some(agent) = snapshot
            .agents
            .iter()
            .find(|agent| agent.pane_id == pane_id)
        else {
            continue;
        };
        let rect = Rect::new(
            detail_content.x,
            detail_content.y + entry as u16,
            detail_content.width,
            1,
        );
        if agent.focused {
            buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
        }
        put_text(
            buffer,
            rect.x.saturating_add(bar),
            rect.y,
            rect.width.saturating_sub(bar).min(2),
            &format!("{:<2}", crate::config::jump_symbol(index).unwrap_or(' ')),
            Style::default().fg(config.agent_number_color.unwrap_or(if agent.focused {
                palette.text
            } else {
                palette.overlay0
            })),
        );
        put_text(
            buffer,
            rect.x.saturating_add(bar + 2),
            rect.y,
            rect.width.saturating_sub(bar + 2),
            config.state_presentation.agent_icon(
                agent.agent_status,
                Background::from_snapshot(snapshot, &agent.pane_id),
                agent.state_change_seq,
                config,
            ),
            Style::default().fg(config.state_color(agent.agent_status)),
        );
        super::sidebar_chrome::draw_active_border(buffer, rect, agent.focused, config, 0);
        hits.agents.push((rect, pane_id));
    }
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
        if super::super::global_menu::global_menu_attention(snapshot) {
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.overlay0)
        },
    );
}

pub(crate) fn render_sidebar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    render_sidebar_background(buffer, area, palette);
    hits.sidebar_divider = if area.is_empty() {
        Rect::default()
    } else {
        Rect::new(area.right().saturating_sub(1), area.y, 1, area.height)
    };
    let search = state.filter();
    let (search_row, lists) = super::sidebar_search::split_sidebar(area, state.search_row);
    hits.sidebar_search = search_row;
    super::sidebar_search::render_field(buffer, search_row, state.search, palette);
    let (workspace_area, detail_area) =
        crate::ui::expanded_sidebar_sections(lists, state.sidebar_section_split);
    hits.sidebar_section_divider =
        crate::ui::sidebar_section_divider_rect(lists, state.sidebar_section_split);
    // Results are flat: a collapsed group stands for itself.
    let no_groups = HashSet::new();
    let collapsed_groups = match search {
        Some(_) => &no_groups,
        None => state.collapsed_groups,
    };
    let entries = match search {
        Some(search) => search.entries_in(snapshot),
        None => workspace_entries(snapshot, collapsed_groups, Some(&config.sort_motion)),
    };
    let header_count = match search {
        Some(_) => entries.len(),
        None => snapshot.workspaces.len(),
    };
    if !config.color_bars() {
        put_text(
            buffer,
            workspace_area.x,
            workspace_area.y,
            workspace_area.width,
            &super::sidebar_chrome::header_label(config, "spaces", header_count),
            super::sidebar_chrome::header_style(config),
        );
        render_host_label(buffer, workspace_area, snapshot, config);
    }

    let body = Rect::new(
        workspace_area.x,
        workspace_area.y.saturating_add(WORKSPACE_HEADER_ROWS),
        workspace_area.width,
        workspace_area
            .height
            .saturating_sub(WORKSPACE_HEADER_ROWS + 1),
    );
    hits.workspace_body = body;
    let reserve_space_icon = has_space_appearance(snapshot);
    let row_heights = entries
        .iter()
        .map(|entry| {
            snapshot
                .workspaces
                .get(entry.index)
                .map(|workspace| {
                    workspace_rows(
                        snapshot,
                        workspace,
                        displayed_workspace_status(snapshot, workspace, collapsed_groups),
                        entry.indented,
                        None,
                        reserve_space_icon,
                        &config.spaces,
                    )
                    .len()
                    .max(1)
                    .min(u16::MAX as usize) as u16
                })
                .unwrap_or(1)
        })
        .collect::<Vec<_>>();
    let gaps = entries
        .iter()
        .enumerate()
        .map(|(index, _)| {
            entries
                .get(index + 1)
                .map_or(0, |next| u16::from(!next.indented) * config.spaces.row_gap)
        })
        .collect::<Vec<_>>();
    let (mut metrics, mut reserve, mut count) = super::sidebar_overflow::list_metrics(
        &row_heights,
        &gaps,
        body.height,
        *state.workspace_scroll,
        config.sidebar_overflow.edge_rows(),
    );
    let reveal = match search {
        Some(search) => search.reveals(),
        None => !body.is_empty() && std::mem::take(state.reveal_focused_workspace),
    };
    if reveal {
        if let Some(target) = entries.iter().position(|entry| {
            let workspace = &snapshot.workspaces[entry.index];
            match search {
                Some(search) => {
                    search.selects_space(state.active_endpoint_id, &workspace.workspace_id)
                }
                None => workspace.focused,
            }
        }) {
            *state.workspace_scroll = super::sidebar_overflow::reveal_start(
                &row_heights,
                &gaps,
                body.height,
                *state.workspace_scroll,
                target,
                config.sidebar_overflow.edge_rows(),
            );
            (metrics, reserve, count) = super::sidebar_overflow::list_metrics(
                &row_heights,
                &gaps,
                body.height,
                *state.workspace_scroll,
                config.sidebar_overflow.edge_rows(),
            );
        }
    }
    hits.workspace_max_scroll = metrics.max_offset_from_bottom;
    hits.workspace_scroll_metrics = Some(metrics);
    *state.workspace_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    let bar_states = config
        .color_bars()
        .then(|| super::sidebar_bars::SpaceBarStates::new(snapshot, collapsed_groups));
    let items = entries
        .iter()
        .map(|entry| {
            let workspace = &snapshot.workspaces[entry.index];
            let mut item = super::sidebar_overflow::item(
                displayed_workspace_status(snapshot, workspace, collapsed_groups),
                entry.pin_rank,
            );
            item.bar = bar_states.as_ref().and_then(|states| states.of(workspace));
            item
        })
        .collect::<Vec<_>>();
    if config.color_bars() {
        let host = host_label(snapshot, config);
        super::sidebar_bars::draw_header(
            buffer,
            workspace_area,
            ("spaces", palette.accent),
            header_count,
            &items.iter().map(|item| item.bar).collect(),
            host.as_deref().map(|text| super::sidebar_bars::HeaderEnd {
                text,
                style: Style::default().fg(palette.overlay0),
                keep: false,
            }),
            config,
        );
    }
    if search.is_some() && entries.is_empty() {
        super::sidebar_search::render_no_match(buffer, body, palette);
    }
    let mut visible = Vec::new();
    let mut y = body.y + reserve.top;
    let bottom = body.bottom().saturating_sub(reserve.bottom);
    for (entry_position, entry) in entries
        .iter()
        .enumerate()
        .skip(*state.workspace_scroll)
        .take(count)
    {
        let Some(workspace) = snapshot.workspaces.get(entry.index) else {
            continue;
        };
        let status = displayed_workspace_status(snapshot, workspace, collapsed_groups);
        let rows = workspace_rows(
            snapshot,
            workspace,
            status,
            entry.indented,
            None,
            reserve_space_icon,
            &config.spaces,
        );
        let row_height = (rows.len().max(1).min(u16::MAX as usize) as u16)
            .min(body.height.saturating_sub(reserve.top + reserve.bottom));
        if y.saturating_add(row_height) > bottom {
            break;
        }
        let rect = Rect::new(body.x, y, content_width, row_height);
        let selected = state.selects_space(state.active_endpoint_id, &workspace.workspace_id);
        let dragged = state.dragged_workspace_id == Some(workspace.workspace_id.as_str());
        visible.push(super::sidebar_overflow::VisibleItem {
            index: entry_position,
            rect,
            exempt: workspace.focused || selected || dragged,
        });
        if selected {
            buffer.set_style(rect, Style::default().bg(palette.selection_bg));
        } else if dragged {
            buffer.set_style(rect, Style::default().bg(palette.surface1));
        } else if workspace.focused {
            buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
        }
        let turns = space_icon_turns(snapshot, workspace, status, collapsed_groups);
        hits.space_icon_turns |= turns;
        render_workspace_rows(
            buffer,
            rect,
            SpaceRowState { status, turns },
            config,
            entry,
            rows,
            workspace.focused,
            selected,
            state.spaces_have_cursor(),
            dragged,
            palette,
        );
        let group_toggle = if search.is_some() {
            None
        } else {
            render_parent_group_toggle(
                buffer,
                rect,
                snapshot,
                entry.index,
                collapsed_groups,
                config,
            )
        };
        if let Some(marker) = super::pins::workspace_marker(rect, entry, config) {
            hits.pin_markers.push((
                marker,
                state.active_endpoint_id.clone(),
                crate::api::schema::Method::WorkspaceUnpin(crate::api::schema::WorkspaceTarget {
                    workspace_id: workspace.workspace_id.clone(),
                }),
            ));
        }
        hits.workspaces.push(WorkspaceHit {
            rect,
            endpoint_id: ClientEndpointId::Local,
            workspace_id: workspace.workspace_id.clone(),
            indented: entry.indented,
            group_toggle,
        });
        let gap = entries
            .get(entry_position + 1)
            .map_or(0, |next| u16::from(!next.indented) * config.spaces.row_gap);
        y = y.saturating_add(row_height + gap);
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

    if let Some(row) = state.workspace_drop_indicator_row.filter(|row| {
        *row >= workspace_area.y.saturating_add(1)
            && *row < workspace_area.bottom().saturating_sub(1)
    }) {
        put_text(
            buffer,
            body.x,
            row,
            body.width,
            &"─".repeat(body.width as usize),
            Style::default().fg(palette.accent),
        );
    }

    let footer_y = workspace_area.bottom().saturating_sub(1);
    if config.mouse_capture && config.color_bars() {
        super::sidebar_bars::draw_footer(
            buffer,
            workspace_area,
            hits.sidebar_section_divider,
            None,
            super::super::global_menu::global_menu_attention(snapshot),
            config,
            hits,
        );
    } else if config.mouse_capture {
        hits.new_workspace = Rect::new(
            workspace_area.x,
            footer_y,
            5.min(workspace_area.width),
            u16::from(workspace_area.height > 0),
        );
        put_text(
            buffer,
            workspace_area.x,
            footer_y,
            workspace_area.width,
            " new",
            Style::default().fg(palette.overlay0),
        );
        let attention = super::super::global_menu::global_menu_attention(snapshot);
        let launcher_width = if attention { 8 } else { 6 }.min(workspace_area.width);
        hits.global_launcher = Rect::new(
            workspace_area.right().saturating_sub(launcher_width),
            footer_y,
            launcher_width,
            1,
        );
        if attention {
            let start_x = workspace_area.right().saturating_sub(6);
            put_text(
                buffer,
                start_x,
                footer_y,
                2,
                "● ",
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            );
            put_text(
                buffer,
                start_x.saturating_add(2),
                footer_y,
                4,
                "menu",
                Style::default().fg(palette.overlay0),
            );
        } else {
            put_right_text(
                buffer,
                workspace_area,
                footer_y,
                "menu",
                Style::default().fg(palette.overlay0),
            );
        }
    }

    super::render_agent_panel(
        buffer,
        detail_area,
        snapshot,
        config,
        state.active_endpoint_id,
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

/// Worktree keys whose spaces form a group: a main checkout plus at least
/// one linked worktree.
pub(crate) fn grouped_worktree_keys(snapshot: &ClientShellSnapshot) -> HashSet<&str> {
    let mut kinds = HashMap::<&str, (bool, bool)>::new();
    for worktree in snapshot
        .workspaces
        .iter()
        .filter_map(|workspace| workspace.worktree.as_ref())
    {
        let (linked, main) = kinds.entry(&worktree.key).or_default();
        if worktree.is_linked_worktree {
            *linked = true;
        } else {
            *main = true;
        }
    }
    kinds
        .into_iter()
        .filter(|(_, (linked, main))| *linked && *main)
        .map(|(key, _)| key)
        .collect()
}

/// The space list in drawn order. `motion` applies the bubble-motion
/// projection; pass `None` only for the sorted target itself or for lists
/// that never animate.
pub(crate) fn workspace_entries(
    snapshot: &ClientShellSnapshot,
    collapsed_groups: &HashSet<String>,
    motion: Option<&crate::client::shell::sort_motion::SortMotion>,
) -> Vec<WorkspaceEntry> {
    let order = motion
        .map(|motion| motion.workspace_order)
        .unwrap_or_default();
    workspace_entries_in(snapshot, collapsed_groups, motion, order)
}

/// [`workspace_entries`] under an explicit `ui.workspace_order`, for the sorted
/// target, which passes no motion.
pub(crate) fn workspace_entries_in(
    snapshot: &ClientShellSnapshot,
    collapsed_groups: &HashSet<String>,
    motion: Option<&crate::client::shell::sort_motion::SortMotion>,
    order: crate::config::StatusOrder,
) -> Vec<WorkspaceEntry> {
    let mut entries = workspace_tree_entries(snapshot, collapsed_groups);
    let grouped = grouped_worktree_keys(snapshot);
    super::pins::order_workspaces(snapshot, &grouped, order, &mut entries);
    if let Some(motion) = motion {
        motion.project_workspaces(snapshot, &grouped, &mut entries);
    }
    number_workspace_entries(snapshot, collapsed_groups, &mut entries);
    if let Some(name) = motion.and_then(|motion| motion.zero_space.as_deref()) {
        super::pins::lead_with_zero(snapshot, name, &mut entries);
    }
    entries
}

/// The spaces of one machine as a tree in snapshot order, before any pin or
/// priority ordering: each worktree group is its parent followed by its
/// children, a collapsed group shows only its focused child. The merged spaces
/// list (fork issue 420) takes this and orders the units itself.
pub(crate) fn workspace_tree_entries(
    snapshot: &ClientShellSnapshot,
    collapsed_groups: &HashSet<String>,
) -> Vec<WorkspaceEntry> {
    let mut members = HashMap::<&str, Vec<usize>>::new();
    for (index, workspace) in snapshot.workspaces.iter().enumerate() {
        if let Some(worktree) = &workspace.worktree {
            members.entry(&worktree.key).or_default().push(index);
        }
    }
    let grouped = grouped_worktree_keys(snapshot);
    let mut emitted = HashSet::<&str>::new();
    let mut entries = Vec::new();
    for (index, workspace) in snapshot.workspaces.iter().enumerate() {
        let Some(worktree) = workspace
            .worktree
            .as_ref()
            .filter(|worktree| grouped.contains(worktree.key.as_str()))
        else {
            entries.push(WorkspaceEntry {
                pin_rank: None,
                visible_index: 0,
                group_collapsed: None,
                index,
                indented: false,
                last_child: false,
            });
            continue;
        };
        if !emitted.insert(&worktree.key) {
            continue;
        }
        let Some(group_members) = members.get(worktree.key.as_str()) else {
            continue;
        };
        for parent in group_members.iter().copied().filter(|member| {
            snapshot.workspaces[*member]
                .worktree
                .as_ref()
                .is_some_and(|worktree| !worktree.is_linked_worktree)
        }) {
            entries.push(WorkspaceEntry {
                pin_rank: None,
                visible_index: 0,
                group_collapsed: None,
                index: parent,
                indented: false,
                last_child: false,
            });
        }
        if collapsed_groups.contains(&worktree.key) {
            if let Some(active) = group_members.iter().copied().find(|member| {
                let workspace = &snapshot.workspaces[*member];
                workspace.focused
                    && workspace
                        .worktree
                        .as_ref()
                        .is_some_and(|worktree| worktree.is_linked_worktree)
            }) {
                entries.push(WorkspaceEntry {
                    pin_rank: None,
                    visible_index: 0,
                    group_collapsed: None,
                    index: active,
                    indented: true,
                    last_child: true,
                });
            }
            continue;
        }
        let children = group_members
            .iter()
            .copied()
            .filter(|member| {
                snapshot.workspaces[*member]
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| worktree.is_linked_worktree)
            })
            .collect::<Vec<_>>();
        for (child_index, child) in children.iter().enumerate() {
            entries.push(WorkspaceEntry {
                pin_rank: None,
                visible_index: 0,
                group_collapsed: None,
                index: *child,
                indented: true,
                last_child: child_index + 1 == children.len(),
            });
        }
    }
    entries
}

/// Gives each entry its drawn position and, for a group parent, whether the
/// group is collapsed.
pub(crate) fn number_workspace_entries(
    snapshot: &ClientShellSnapshot,
    collapsed_groups: &HashSet<String>,
    entries: &mut [WorkspaceEntry],
) {
    let grouped = grouped_worktree_keys(snapshot);
    for (visible_index, entry) in entries.iter_mut().enumerate() {
        entry.visible_index = visible_index;
        entry.group_collapsed = snapshot.workspaces[entry.index]
            .worktree
            .as_ref()
            .filter(|worktree| {
                !worktree.is_linked_worktree && grouped.contains(worktree.key.as_str())
            })
            .map(|worktree| collapsed_groups.contains(&worktree.key));
    }
}

fn parent_group_key(snapshot: &ClientShellSnapshot, index: usize) -> Option<String> {
    let workspace = snapshot.workspaces.get(index)?;
    let worktree = workspace.worktree.as_ref()?;
    if worktree.is_linked_worktree {
        return None;
    }
    snapshot
        .workspaces
        .iter()
        .any(|candidate| {
            candidate.worktree.as_ref().is_some_and(|candidate| {
                candidate.key == worktree.key && candidate.is_linked_worktree
            })
        })
        .then(|| worktree.key.clone())
}

pub(in crate::client::shell) fn workspace_close_is_group(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
) -> bool {
    let Some(worktree) = workspace
        .worktree
        .as_ref()
        .filter(|worktree| !worktree.is_linked_worktree)
    else {
        return false;
    };
    let mut has_child = false;
    for member in &snapshot.workspaces {
        if member.workspace_id == workspace.workspace_id {
            continue;
        }
        if let Some(candidate) = member
            .worktree
            .as_ref()
            .filter(|candidate| candidate.key == worktree.key)
        {
            if !candidate.is_linked_worktree {
                return false;
            }
            has_child = true;
        }
    }
    has_child
}

pub(in crate::client::shell) fn render_parent_group_toggle(
    buffer: &mut Buffer,
    workspace_rect: Rect,
    snapshot: &ClientShellSnapshot,
    workspace_index: usize,
    collapsed_groups: &HashSet<String>,
    config: &ClientShellConfig,
) -> Option<(Rect, String)> {
    let key = parent_group_key(snapshot, workspace_index)?;
    let toggle = Rect::new(
        workspace_rect.x.saturating_add(u16::from(
            config.sidebar_active_border == crate::config::SidebarActiveBorderConfig::Left,
        )),
        workspace_rect.y,
        1,
        1,
    );
    put_text(
        buffer,
        toggle.x,
        toggle.y,
        toggle.width,
        if collapsed_groups.contains(&key) {
            "▸"
        } else {
            "▾"
        },
        Style::default().fg(config.palette.accent),
    );
    // Preserve the fork's full-card trailing chevron hit cell.
    Some((
        Rect::new(
            workspace_rect.right().saturating_sub(1),
            workspace_rect.y,
            1,
            1,
        ),
        key,
    ))
}

pub(in crate::client::shell) fn displayed_workspace_status(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
    collapsed_groups: &HashSet<String>,
) -> crate::api::schema::AgentStatus {
    if collapsed_group(workspace, collapsed_groups).is_none() {
        return workspace.agent_status;
    }
    snapshot
        .workspaces
        .iter()
        .filter(|candidate| row_shows_workspace(workspace, candidate, collapsed_groups))
        .map(|candidate| candidate.agent_status)
        .max_by_key(|status| display_status_priority(*status))
        .unwrap_or(workspace.agent_status)
}

/// The key of the group `workspace` heads, while that group is collapsed.
fn collapsed_group<'a>(
    workspace: &'a ClientShellWorkspace,
    collapsed_groups: &HashSet<String>,
) -> Option<&'a str> {
    workspace
        .worktree
        .as_ref()
        .filter(|group| !group.is_linked_worktree && collapsed_groups.contains(&group.key))
        .map(|group| group.key.as_str())
}

/// Whether the row of `workspace` stands for `candidate`: for itself, and for
/// the linked worktrees of its group while that group is collapsed.
fn row_shows_workspace(
    workspace: &ClientShellWorkspace,
    candidate: &ClientShellWorkspace,
    collapsed_groups: &HashSet<String>,
) -> bool {
    candidate.workspace_id == workspace.workspace_id
        || collapsed_group(workspace, collapsed_groups)
            .zip(candidate.worktree.as_ref())
            .is_some_and(|(key, member)| member.is_linked_worktree && member.key == key)
}

/// What the state icon of a space row shows.
#[derive(Clone, Copy)]
pub(in crate::client::shell) struct SpaceRowState {
    pub(in crate::client::shell) status: crate::api::schema::AgentStatus,
    /// The icon and the light on the name move, see [`space_icon_turns`].
    pub(in crate::client::shell) turns: bool,
}

/// Whether the icon of a space row turns (fork issue 540): the row shows
/// `Working` because of an agent in a turn of its own. An agent that only
/// waits for its background work leaves the icon still.
pub(in crate::client::shell) fn space_icon_turns(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
    status: crate::api::schema::AgentStatus,
    collapsed_groups: &HashSet<String>,
) -> bool {
    use crate::api::schema::AgentStatus::Working;
    if status != Working {
        return false;
    }
    // Runs per drawn space and render: only the row of a collapsed group, and
    // only for an agent outside its own space, looks through the other spaces.
    let group = collapsed_group(workspace, collapsed_groups).is_some();
    snapshot.agents.iter().any(|agent| {
        agent.agent_status == Working
            && (agent.workspace_id == workspace.workspace_id
                || group
                    && snapshot.workspaces.iter().any(|candidate| {
                        candidate.workspace_id == agent.workspace_id
                            && row_shows_workspace(workspace, candidate, collapsed_groups)
                    }))
            && !Background::from_snapshot(snapshot, &agent.pane_id).work
    })
}

/// The host name a header shows with `ui.show_host`, in the header's case.
fn host_label(snapshot: &ClientShellSnapshot, config: &ClientShellConfig) -> Option<String> {
    let host = snapshot
        .resource_facts
        .as_ref()
        .filter(|_| config.show_host)
        .and_then(|facts| facts.host_label.as_deref())?;
    Some(
        if config.sidebar_style == crate::config::SidebarStyleConfig::Editorial {
            host.to_uppercase()
        } else {
            host.to_lowercase()
        },
    )
}

pub(super) fn render_host_label(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
) {
    if area.is_empty() {
        return;
    }
    let Some(label) = host_label(snapshot, config) else {
        return;
    };
    let width = super::render::display_width(&label);
    if width == 0 || area.width < 7 + 2 + width + 1 {
        return;
    }
    put_text(
        buffer,
        area.right() - width - 1,
        area.y,
        width,
        &label,
        super::sidebar_chrome::header_style(config),
    );
}

/// Whether any space of this endpoint has an icon or a colour (fork issue
/// 528). A list where none has one draws no `space_icon` slot at all.
pub(in crate::client::shell) fn has_space_appearance(snapshot: &ClientShellSnapshot) -> bool {
    snapshot
        .resource_facts
        .as_ref()
        .and_then(|facts| facts.workspace_appearance.as_ref())
        .is_some_and(|appearance| !appearance.is_empty())
}

/// The `space_icon` value of a space in `snapshot`, whose server holds its
/// appearance. `reserve` says some space in the same list has one.
pub(in crate::client::shell) fn space_icon<'a>(
    snapshot: &'a ClientShellSnapshot,
    workspace_id: &str,
    reserve: bool,
) -> Option<crate::ui::SpaceIconValue<'a>> {
    let appearance = snapshot
        .resource_facts
        .as_ref()
        .and_then(|facts| facts.workspace_appearance.as_ref())
        .and_then(|appearance| appearance.get(workspace_id));
    crate::ui::SpaceIconValue::resolve(
        appearance.and_then(|appearance| appearance.glyph.as_deref()),
        appearance.and_then(|appearance| appearance.color.as_deref()),
        reserve,
    )
}

// One argument per fact a space row shows; a struct would only rename them.
#[allow(clippy::too_many_arguments)]
pub(in crate::client::shell) fn workspace_rows(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
    status: crate::api::schema::AgentStatus,
    indented: bool,
    machine: Option<&str>,
    reserve_space_icon: bool,
    config: &SpacesSidebarConfig,
) -> Vec<Vec<crate::ui::ResolvedToken>> {
    let head = snapshot
        .resource_facts
        .as_ref()
        .and_then(|facts| facts.workspace_heads.as_ref())
        .and_then(|heads| heads.get(&workspace.workspace_id))
        .map(|head| head.label.as_str())
        .or(workspace.branch.as_deref());
    let label = if indented && !workspace.custom_label {
        head.and_then(|branch| branch.strip_prefix("worktree/").or(Some(branch)))
            .unwrap_or(&workspace.label)
    } else {
        &workspace.label
    };
    let token_values = workspace.tokens.iter().cloned().collect::<HashMap<_, _>>();
    crate::ui::sidebar_space_rows(
        config,
        crate::ui::SpaceTokenContext {
            machine,
            space_icon: space_icon(snapshot, &workspace.workspace_id, reserve_space_icon),
            workspace: label,
            branch: head,
            state_text: status_text(status),
            ahead_behind: workspace.git_ahead_behind,
            tokens: &token_values,
            suppress_git_details: indented,
        },
    )
}

pub(in crate::client::shell) fn render_workspace_rows(
    buffer: &mut Buffer,
    area: Rect,
    SpaceRowState { status, turns }: SpaceRowState,
    config: &ClientShellConfig,
    entry: &WorkspaceEntry,
    rows: Vec<Vec<crate::ui::ResolvedToken>>,
    focused: bool,
    selected: bool,
    navigating: bool,
    dragged: bool,
    palette: &Palette,
) {
    use crate::config::{SidebarActiveBorderConfig, SidebarStyleConfig};
    let editorial = config.sidebar_style == SidebarStyleConfig::Editorial;
    let jump = config
        .show_workspace_numbers
        .then(|| {
            config
                .keybinds
                .keybinds
                .workspace_jump_symbol(entry.visible_index)
        })
        .flatten();
    let label = super::sidebar_chrome::number_label(jump, &config.workspace_number_prefix);
    let number_color = config.workspace_number_color.unwrap_or(palette.overlay0);
    let bar = u16::from(config.sidebar_active_border == SidebarActiveBorderConfig::Left);
    let lead = if entry.indented {
        3
    } else if entry.group_collapsed.is_some() {
        2
    } else {
        1
    };
    let secondary_lead: u16 = if entry.indented { 5 } else { 3 };
    let background = if selected {
        Some(workspace_selection_background(palette))
    } else if dragged {
        Some(palette.surface1)
    } else if focused {
        Some(workspace_active_background(palette, navigating))
    } else {
        None
    };
    if let Some(bg) = background {
        buffer.set_style(area, Style::default().bg(bg));
    }
    for (row_index, row) in rows.iter().take(usize::from(area.height)).enumerate() {
        let y = area.y + row_index as u16;
        let indent = bar + if row_index == 0 { lead } else { secondary_lead };
        if !editorial && row_index == 1 {
            if let Some(jump) = jump {
                buffer.set_stringn(
                    area.x + bar + lead,
                    y,
                    jump.to_string(),
                    1,
                    Style::default().fg(number_color),
                );
            }
        }
        let name = Style::default()
            .fg(if focused || selected || dragged {
                palette.text
            } else {
                palette.subtext0
            })
            .add_modifier(Modifier::BOLD);
        let secondary = Style::default().fg(if focused || selected {
            palette.mauve
        } else {
            palette.overlay0
        });
        let secondary = if editorial && !(focused || selected) {
            secondary.add_modifier(Modifier::DIM)
        } else {
            secondary
        };
        let reserve = if editorial && row_index == 0 {
            super::sidebar_chrome::number_reserve(&label, config.sidebar_active_border)
        } else {
            0
        };
        let width = area.width.saturating_sub(indent + reserve);
        let spans = crate::ui::resolved_token_spans_with(
            row,
            (
                config.space_state_icon(status, turns),
                Style::default().fg(config.state_color(status)),
            ),
            Style::default()
                .fg(config.state_color(status))
                .add_modifier(Modifier::DIM),
            name,
            secondary,
            secondary,
            palette,
            usize::from(width),
            |text, style| {
                if config.moves(turns) {
                    super::space_light::lit_name(
                        &text,
                        style,
                        config.spinner_frame,
                        // White does not show on a name in the text colour.
                        if style.fg == name.fg {
                            config.state_color(status)
                        } else {
                            super::space_light::light_for(palette.text)
                        },
                    )
                } else {
                    vec![ratatui::text::Span::styled(text, style)]
                }
            },
        );
        if width > 0 {
            Paragraph::new(Line::from(spans)).render(
                Rect::new(area.x.saturating_add(indent), y, width, 1),
                buffer,
            );
        }
    }
    if let Some(rank) = entry.pin_rank {
        if area.width > bar + lead - 1 {
            buffer.set_stringn(
                area.x + bar + lead - 1,
                area.y,
                "↑",
                1,
                Style::default().fg(super::pins::marker_color(rank)),
            );
        }
    }
    if editorial {
        super::sidebar_chrome::draw_number(
            buffer,
            area,
            area.y,
            &label,
            number_color,
            config.sidebar_active_border,
        );
    }
    // Span writes preserve the prefilled band; the active bar wins its own column.
    super::sidebar_chrome::draw_active_border(buffer, area, focused, config, config.spaces.row_gap);
}

#[cfg(test)]
mod head_host_tests {
    use super::*;
    #[test]
    fn detached_head_keeps_second_row_without_reinterpreting_branch() {
        let mut snapshot = super::super::tests::snapshot();
        snapshot.workspaces[0].branch = None;
        snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
            workspace_heads: Some(
                [(
                    "ws_1".into(),
                    crate::protocol::ClientWorkspaceHead {
                        label: "rebase @a620c06".into(),
                        short_oid: "a620c06".into(),
                        operation: Some("rebase".into()),
                    },
                )]
                .into(),
            ),
            ..Default::default()
        });
        let config = ClientShellConfig::from_config(&Config::default());
        let rows = workspace_rows(
            &snapshot,
            &snapshot.workspaces[0],
            crate::api::schema::AgentStatus::Idle,
            false,
            None,
            false,
            &config.spaces,
        );
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().flatten().any(|token| matches!(&token.kind, crate::ui::ResolvedTokenKind::Branch(text) if text == "rebase @a620c06")));
        assert!(snapshot.workspaces[0].branch.is_none());
        snapshot.resource_facts = None;
        let rows = workspace_rows(
            &snapshot,
            &snapshot.workspaces[0],
            crate::api::schema::AgentStatus::Idle,
            false,
            None,
            false,
            &config.spaces,
        );
        assert_eq!(rows.len(), 1, "older endpoints retain the no-branch layout");
    }
    #[test]
    fn connected_host_casing_follows_header_and_narrow_or_disabled_hides_it() {
        let mut snapshot = super::super::tests::snapshot();
        snapshot.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
            host_label: Some("RemoteHost".into()),
            ..Default::default()
        });
        let mut config = ClientShellConfig::from_config(&Config::default());
        for (style, expected) in [
            (crate::config::SidebarStyleConfig::Editorial, "REMOTEHOST"),
            (crate::config::SidebarStyleConfig::Default, "remotehost"),
        ] {
            config.sidebar_style = style;
            let area = Rect::new(0, 0, 30, 1);
            let mut buffer = Buffer::empty(area);
            render_host_label(&mut buffer, area, &snapshot, &config);
            let row: String = (0..30).map(|x| buffer[(x, 0)].symbol()).collect();
            assert!(row.ends_with(&format!("{expected} ")));
        }
        for (enabled, width) in [(false, 30), (true, 15)] {
            config.show_host = enabled;
            let area = Rect::new(0, 0, width, 1);
            let mut buffer = Buffer::empty(area);
            render_host_label(&mut buffer, area, &snapshot, &config);
            assert!(buffer.content.iter().all(|cell| cell.symbol() == " "));
        }
    }
}
