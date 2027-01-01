use super::*;

#[path = "../shell/overlays.rs"]
mod overlays;
#[path = "../shell/sidebar.rs"]
pub(in crate::client::shell) mod sidebar;
#[path = "../shell/tabs.rs"]
mod tabs;

pub(super) use super::agent_sidebar::render_agent_panel;
pub(super) use super::aggregate_navigation::navigator_rows as client_navigator_rows;
pub(super) use overlays::navigator_columns;
#[cfg(test)]
pub(super) use overlays::navigator_status_measure;
pub(super) use overlays::{panel, render_client_overlay, render_context_menu, render_global_menu};
pub(super) use sidebar::{render_collapsed_sidebar, render_sidebar};
pub(super) use tabs::{
    centered_tab_scroll, max_tab_scroll, notification_text, render_tab_bar, tab_bar_status_width,
    tab_drop_indicator_x, TabBarNotification, NOTIFICATION_CHIP_MAX_WIDTH,
};

pub(in crate::client::shell) fn render_sidebar_background(
    buffer: &mut Buffer,
    area: Rect,
    palette: &Palette,
) {
    buffer.set_style(area, Style::default().bg(palette.sidebar_bg));
    let separator_x = area.right().saturating_sub(1);
    for y in area.y..area.bottom() {
        if let Some(cell) = buffer.cell_mut((separator_x, y)) {
            cell.set_symbol("│");
            cell.set_style(Style::default().fg(palette.surface_dim));
        }
    }
}

pub(super) fn render_mode_bar(
    buffer: &mut Buffer,
    pane_area: Rect,
    mode: ClientShellMode,
    copy_mode: Option<&ClientCopyModeState>,
    endpoint_error: Option<&str>,
    update_available: bool,
    keybinds: &LiveKeybindConfig,
    palette: &Palette,
) -> Option<Rect> {
    if (mode == ClientShellMode::Terminal && endpoint_error.is_none()) || pane_area.is_empty() {
        return None;
    }

    let bar = Rect::new(
        pane_area.x,
        pane_area.y + pane_area.height.saturating_sub(1),
        pane_area.width,
        1,
    );
    let base = Style::default().fg(palette.overlay0).bg(palette.panel_bg);
    for x in bar.x..bar.x + bar.width {
        buffer[(x, bar.y)].set_symbol(" ").set_style(base);
    }

    // A mode keeps its own colour for its chip and its keys; the accent is the colour of the
    // modes without one (docs/ui-style.md, Mode colour).
    let mode_colour = if mode == ClientShellMode::Resize {
        palette.resize_violet()
    } else {
        palette.accent
    };
    let key = Style::default()
        .fg(mode_colour)
        .bg(palette.panel_bg)
        .add_modifier(Modifier::BOLD);
    let mode_style = Style::default()
        .fg(match palette.panel_bg {
            ratatui::style::Color::Reset => palette.surface_dim,
            color => color,
        })
        .bg(mode_colour)
        .add_modifier(Modifier::BOLD);
    let prefix_rhs = |bindings: &crate::config::ActionKeybinds| {
        bindings
            .prefix_rhs_label()
            .unwrap_or_else(|| "unset".to_owned())
    };

    let mut segments = Vec::<(String, Style)>::new();
    if let Some(error) = endpoint_error {
        segments.extend([
            (" ERROR ".to_owned(), mode_style),
            (format!(" {error}"), base),
        ]);
    } else {
        match mode {
            ClientShellMode::Prefix | ClientShellMode::Navigate => {
                segments.extend([
                    (" NAVIGATE ".to_owned(), mode_style),
                    (" ".to_owned(), base),
                    ("esc".to_owned(), key),
                    (" back  ".to_owned(), base),
                    ("↑ / ↓".to_owned(), key),
                    (" ws  ".to_owned(), base),
                    ("⇥".to_owned(), key),
                    (" pane  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.goto), key),
                    (" navigator  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.new_tab), key),
                    (" new tab  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.split_vertical), key),
                    (" split│  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.split_horizontal), key),
                    (" split─  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.close_pane), key),
                    (" close  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.zoom), key),
                    (" zoom  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.resize_mode), key),
                    (" resize  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.balance_panes), key),
                    (" balance  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.next_layout), key),
                    (" layout  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.help), key),
                    (" keybinds  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.settings), key),
                    (" settings  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.detach), key),
                    (" detach".to_owned(), base),
                ]);
            }
            ClientShellMode::Resize => {
                segments.extend([
                    (" RESIZE ".to_owned(), mode_style),
                    ("  ".to_owned(), base),
                    ("h/l".to_owned(), key),
                    (" width  ".to_owned(), base),
                    ("j/k".to_owned(), key),
                    (" height  ".to_owned(), base),
                    ("esc".to_owned(), key),
                    (" done".to_owned(), base),
                ]);
            }
            ClientShellMode::Copy => {
                let copy_mode = copy_mode?;
                if let Some(prompt) = copy_mode.search_prompt.as_ref() {
                    let marker = match prompt.direction {
                        crate::api::schema::PaneCopySearchDirection::Forward => "/",
                        crate::api::schema::PaneCopySearchDirection::Backward => "?",
                    };
                    buffer.set_stringn(bar.x, bar.y, " COPY ", usize::from(bar.width), mode_style);
                    let prefix = 8.min(bar.width);
                    if bar.width >= 8 {
                        buffer.set_string(bar.x + 7, bar.y, marker, key);
                    }
                    let footer = "  enter search  esc cancel";
                    let footer_width = if bar.width >= 50 {
                        footer.len() as u16
                    } else {
                        0
                    };
                    let field = Rect::new(
                        bar.x + prefix,
                        bar.y,
                        bar.width.saturating_sub(prefix + footer_width),
                        1,
                    );
                    if let Some(cursor) = text_editor::render(
                        buffer,
                        field,
                        &prompt.query,
                        Style::default().fg(palette.text).bg(palette.panel_bg),
                    ) {
                        buffer[(cursor.x, cursor.y)]
                            .set_style(Style::default().fg(palette.panel_bg).bg(palette.text));
                    }
                    if footer_width > 0 {
                        buffer.set_string(bar.right() - footer_width, bar.y, footer, base);
                    }
                    return Some(bar);
                } else {
                    let select = if copy_mode.selection.is_some() {
                        "selecting"
                    } else {
                        "select"
                    };
                    let match_status = copy_mode
                        .search_current_global
                        .map(|current| format!(" {}/{}", current + 1, copy_mode.search_total))
                        .or_else(|| (!copy_mode.search_query.is_empty()).then(|| " 0/0".to_owned()))
                        .unwrap_or_default();
                    let (exit_keys, exit_label) =
                        if copy_mode.search_query.is_empty() && copy_mode.selection.is_none() {
                            ("q/esc", " exit")
                        } else {
                            ("esc", " clear  q exit")
                        };
                    segments.extend([
                        (" COPY ".to_owned(), mode_style),
                        (" ".to_owned(), base),
                        ("h/j/k/l w/b/e { }".to_owned(), key),
                        (" move  ".to_owned(), base),
                        ("^k/^j".to_owned(), key),
                        (" scroll  ".to_owned(), base),
                        ("^e".to_owned(), key),
                        (" end  ".to_owned(), base),
                        ("/ ?".to_owned(), key),
                        (" search  ".to_owned(), base),
                        ("n/N".to_owned(), key),
                        (format!(" repeat{match_status}  "), base),
                        ("v/space".to_owned(), key),
                        (format!(" {select}  "), base),
                        ("y/enter".to_owned(), key),
                        (" copy  ".to_owned(), base),
                        (exit_keys.to_owned(), key),
                        (exit_label.to_owned(), base),
                    ]);
                }
            }
            ClientShellMode::Scroll => {
                segments.extend([
                    (" SCROLL ".to_owned(), mode_style),
                    (" ".to_owned(), base),
                    ("^u/^d".to_owned(), key),
                    (" page  ".to_owned(), base),
                    ("^k/^j".to_owned(), key),
                    (" line  ".to_owned(), base),
                    ("g/G".to_owned(), key),
                    (" top/bottom  ".to_owned(), base),
                    ("^e".to_owned(), key),
                    (" end  ".to_owned(), base),
                    ("q/esc".to_owned(), key),
                    (" exit  keys scroll the app".to_owned(), base),
                ]);
            }
            ClientShellMode::Terminal => unreachable!(),
        }
    }

    let mut x = bar.x;
    let end = bar.x + bar.width;
    for (text, style) in segments {
        if x >= end {
            break;
        }
        let remaining = end - x;
        buffer.set_stringn(x, bar.y, &text, usize::from(remaining), style);
        x = x.saturating_add(
            u16::try_from(UnicodeWidthStr::width(text.as_str()))
                .unwrap_or(u16::MAX)
                .min(remaining),
        );
    }
    if update_available && mode == ClientShellMode::Navigate {
        let width = 13.min(bar.width);
        let area = Rect::new(bar.right().saturating_sub(width), bar.y, width, 1);
        buffer.set_style(area, Style::default().bg(palette.panel_bg));
        put_right_text(
            buffer,
            area,
            area.y,
            " update ready",
            Style::default()
                .fg(palette.accent)
                .bg(palette.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
    }
    Some(bar)
}

pub(super) struct ShellRenderState<'a> {
    pub(super) machine_diagnostics: &'a super::machine_diagnostics::MachineDiagnostics,
    pub(super) endpoints: &'a [ClientShellEndpoint],
    pub(super) active_endpoint_id: &'a ClientEndpointId,
    pub(super) collapsed_endpoints: &'a HashSet<ClientEndpointId>,
    pub(super) collapsed_groups: &'a HashSet<String>,
    pub(super) remote_collapsed_groups: &'a HashMap<ClientEndpointId, HashSet<String>>,
    pub(super) workspace_scroll: &'a mut usize,
    pub(super) agent_scroll: &'a mut usize,
    pub(super) tab_scroll: &'a mut usize,
    pub(super) reveal_focused_workspace: &'a mut bool,
    pub(super) reveal_focused_tab: &'a mut bool,
    pub(super) sidebar_collapsed: bool,
    pub(super) sidebar_section_split: f32,
    pub(super) tab_drag_insert_index: Option<usize>,
    pub(super) selected_workspace_id: Option<&'a WorkspaceNavigationTarget>,
    pub(super) reveal_navigation_workspace: &'a mut bool,
    /// The search field, when it is in use.
    pub(super) search: Option<&'a super::sidebar_search::SidebarSearch>,
    /// The sidebar gives its first row to the search field.
    pub(super) search_row: bool,
    /// The superspaces, when this window has a header for them.
    pub(super) superspaces: Option<&'a super::superspaces::Superspaces>,
    pub(super) dragged_workspace_id: Option<&'a str>,
    pub(super) workspace_drop_indicator_row: Option<u16>,
    /// The notification the tab bar's `notification` entry shows, if any.
    pub(super) tab_bar_notification: Option<&'a ClientVisibleNotification>,
    /// The note the tab bar keeps until it is read, while nothing else is shown.
    pub(super) kept_note: Option<&'a ClientVisibleNotification>,
}

impl<'a> ShellRenderState<'a> {
    /// The snapshot of a machine; `active` is the one being drawn.
    pub(super) fn snapshot_of<'s>(
        &self,
        endpoint_id: &ClientEndpointId,
        active: &'s ClientShellSnapshot,
    ) -> Option<&'s ClientShellSnapshot>
    where
        'a: 's,
    {
        if endpoint_id == self.active_endpoint_id {
            return Some(active);
        }
        self.endpoints
            .iter()
            .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
            .and_then(|endpoint| endpoint.snapshot.as_deref())
    }

    /// The lists of this draw. `shown` is the picture of a window on one machine.
    pub(super) fn lists<'s>(
        &self,
        shown: Option<&'s ClientShellSnapshot>,
        config: &'s ClientShellConfig,
    ) -> super::list_order::Lists<'s>
    where
        'a: 's,
    {
        super::list_order::Lists {
            endpoints: self.endpoints,
            active_endpoint_id: self.active_endpoint_id,
            shown,
            config,
            collapsed: super::list_order::CollapsedGroups::Of {
                local: self.collapsed_groups,
                remote: self.remote_collapsed_groups,
            },
            fold: if self.filter().is_some() {
                super::agent_fold::Fold::Off
            } else {
                config.idle_fold()
            },
            stopped: if self.filter().is_some() {
                super::agent_fold::Fold::Off
            } else {
                config.stopped_fold()
            },
            ghosts: true,
            superspace: self.superspace(),
        }
    }

    /// Draws the superspaces on top of `sidebar`. Returns what is left for the lists.
    pub(super) fn render_superspaces(
        &self,
        buffer: &mut Buffer,
        sidebar: Rect,
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) -> Rect {
        use super::superspaces::header;
        let (header, lists) = header::split(sidebar, self.superspaces, self.search);
        if let Some(superspaces) = self.superspaces {
            let active = self.active_endpoint_id;
            hits.superspaces = header::render(
                buffer,
                header,
                superspaces,
                self.endpoints,
                active,
                self.search,
                config,
            );
        }
        lists
    }

    /// Draws the row of the collapsed sidebar that says that a superspace filters its
    /// lists. Returns what is left for them.
    pub(super) fn render_narrow_superspace(
        &self,
        buffer: &mut Buffer,
        sidebar: Rect,
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) -> Rect {
        let superspaces = self.superspaces.filter(|_| self.superspace().is_some());
        let Some(superspaces) = superspaces.filter(|_| sidebar.height > 1) else {
            return sidebar;
        };
        let row = Rect::new(sidebar.x, sidebar.y, sidebar.width.saturating_sub(1), 1);
        super::superspaces::header::render_narrow(buffer, row, superspaces, self.endpoints, config);
        hits.superspaces.unfold = row;
        Rect::new(sidebar.x, sidebar.y + 1, sidebar.width, sidebar.height - 1)
    }

    /// The superspace that filters the lists.
    pub(super) fn superspace(&self) -> Option<usize> {
        self.superspaces?.chosen()
    }

    /// The search field while a query filters the lists: they show its results.
    pub(super) fn filter(&self) -> Option<&'a super::sidebar_search::SidebarSearch> {
        self.search.filter(|search| search.filtering())
    }

    /// Whether the cursor of the spaces list is on this space.
    pub(super) fn selects_space(&self, endpoint_id: &ClientEndpointId, id: &str) -> bool {
        match self.filter() {
            Some(search) => search.selects_space(endpoint_id, id),
            None => self
                .selected_workspace_id
                .is_some_and(|target| target.matches(endpoint_id, id)),
        }
    }

    /// Whether a cursor is on the spaces list, which then draws the focused row
    /// apart from it.
    pub(super) fn spaces_have_cursor(&self) -> bool {
        self.filter().is_some() || self.selected_workspace_id.is_some()
    }
}

pub(super) fn render_shell(
    buffer: &mut Buffer,
    layout: ClientShellLayout,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    mut state: ShellRenderState<'_>,
) -> ShellHitMap {
    let mut hits = ShellHitMap::default();
    if layout.mobile_header.height > 0 {
        super::mobile::render_mobile_header(
            buffer,
            layout.mobile_header,
            snapshot,
            config,
            &mut hits,
        );
    }
    if layout.sidebar.width > 0 {
        if state.endpoints.len() > 1 {
            if state.sidebar_collapsed {
                super::endpoint_sidebar::render_collapsed(
                    buffer,
                    layout.sidebar,
                    config,
                    &mut state,
                    &mut hits,
                );
            } else {
                super::endpoint_sidebar::render_expanded(
                    buffer,
                    layout.sidebar,
                    Some(snapshot),
                    config,
                    &mut state,
                    &mut hits,
                );
            }
        } else if state.sidebar_collapsed {
            render_collapsed_sidebar(buffer, layout.sidebar, snapshot, config, &state, &mut hits);
        } else {
            render_sidebar(
                buffer,
                layout.sidebar,
                snapshot,
                config,
                &mut state,
                &mut hits,
            );
        }
    }
    if layout.tab_bar.height > 0 && config.tab_bar_style == crate::config::TabBarStyleConfig::Coins
    {
        super::coin_bar::render(
            buffer,
            layout.tab_bar,
            snapshot,
            config,
            &mut state,
            &mut hits,
        );
    } else if layout.tab_bar.height > 0 {
        render_tab_bar(
            buffer,
            layout.tab_bar,
            snapshot,
            config,
            state.tab_scroll,
            state.reveal_focused_tab,
            state.tab_drag_insert_index,
            state
                .tab_bar_notification
                .or(state.kept_note)
                .map(|notification| TabBarNotification {
                    notification,
                    snapshot: state.snapshot_of(&notification.endpoint_id, snapshot),
                    kept: state.tab_bar_notification.is_none(),
                }),
            &mut hits,
        );
    }
    if !config.mouse_capture {
        hits.overflow_edges.clear();
        hits.sidebar_divider = Rect::default();
        hits.sidebar_section_divider = Rect::default();
        hits.workspace_scrollbar = Rect::default();
        hits.agent_scrollbar = Rect::default();
        hits.agent_sort_toggle = Rect::default();
        hits.agent_header = Rect::default();
        hits.idle_agents = Rect::default();
        hits.stopped_agents = Rect::default();
        hits.superspaces = Default::default();
        hits.new_workspace = Rect::default();
        hits.machines.clear();
        hits.workspaces.clear();
        hits.agents.clear();
        hits.endpoint_agents.clear();
        hits.tab_scroll_left = Rect::default();
        hits.tab_scroll_right = Rect::default();
        hits.status_entries = Rect::default();
        hits.new_tab = Rect::default();
        hits.pane_splits.clear();
    }
    hits
}

pub(super) fn put_right_text(buffer: &mut Buffer, area: Rect, y: u16, text: &str, style: Style) {
    let width = display_width(text).min(area.width);
    put_text(
        buffer,
        area.right().saturating_sub(width),
        y,
        width,
        text,
        style,
    );
}

pub(super) fn put_segment(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    right: u16,
    text: &str,
    style: Style,
) -> u16 {
    let width = display_width(text).min(right.saturating_sub(x));
    put_text(buffer, x, y, width, text, style);
    x.saturating_add(width)
}

pub(super) fn put_text(buffer: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) {
    if width == 0 || y >= buffer.area.bottom() || x >= buffer.area.right() {
        return;
    }
    buffer.set_stringn(x, y, text, width as usize, style);
}

pub(super) fn display_width(text: &str) -> u16 {
    UnicodeWidthStr::width(text).min(u16::MAX as usize) as u16
}

#[cfg(test)]
mod port_prefix_bar_tests {
    use super::*;

    #[test]
    fn prefix_bar_matches_the_fork_navigate_chip_hints_and_binding_labels() {
        for config in [
            Config::default(),
            toml::from_str::<Config>(
                "[keys]\nbalance_panes = \"prefix+f11\"\nnext_layout = \"prefix+f12\"\n",
            )
            .unwrap(),
        ] {
            let state = ClientShellState::new(ClientShellConfig::from_config(&config));
            let kb = &state.config.keybinds.keybinds;
            let rhs = |binding: &crate::config::ActionKeybinds| {
                binding.prefix_rhs_label().unwrap_or_else(|| "unset".into())
            };
            let expected = format!(
                " NAVIGATE  esc back  ↑ / ↓ ws  ⇥ pane  {} navigator  {} new tab  {} split│  {} split─  {} close  {} zoom  {} resize  {} balance  {} layout  {} keybinds  {} settings  {} detach",
                rhs(&kb.goto), rhs(&kb.new_tab), rhs(&kb.split_vertical),
                rhs(&kb.split_horizontal), rhs(&kb.close_pane), rhs(&kb.zoom),
                rhs(&kb.resize_mode), rhs(&kb.balance_panes), rhs(&kb.next_layout),
                rhs(&kb.help), rhs(&kb.settings), rhs(&kb.detach),
            );
            for mode in [ClientShellMode::Prefix, ClientShellMode::Navigate] {
                let area = Rect::new(0, 0, 300, 1);
                let mut buffer = Buffer::empty(area);
                assert_eq!(
                    render_mode_bar(
                        &mut buffer,
                        area,
                        mode,
                        None,
                        None,
                        false,
                        &state.config.keybinds,
                        &state.config.palette,
                    ),
                    Some(area)
                );
                let text = (0..area.width)
                    .map(|x| buffer[(x, 0)].symbol())
                    .collect::<String>();
                assert_eq!(text.trim_end(), expected);
                assert_eq!(buffer[(1, 0)].bg, state.config.palette.accent);
                assert!(buffer[(1, 0)].modifier.contains(Modifier::BOLD));
                assert_eq!(buffer[(11, 0)].fg, state.config.palette.accent);
            }
        }
    }
}
