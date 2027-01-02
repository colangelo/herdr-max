use super::*;

fn restore_mode_bar(
    frame: &mut FrameData,
    bar: Option<Rect>,
    cells: Option<&[crate::protocol::CellData]>,
) {
    let (Some(bar), Some(cells)) = (bar, cells) else {
        return;
    };
    let start = usize::from(bar.y) * usize::from(frame.width) + usize::from(bar.x);
    frame.cells[start..start + usize::from(bar.width)].clone_from_slice(cells);
    if frame
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.y == bar.y)
    {
        frame.cursor = None;
    }
}

impl ClientShellState {
    fn compose_unavailable(&mut self, cols: u16, rows: u16) -> FrameData {
        let layout = self.layout(cols, rows);
        let mut buffer = Buffer::empty(Rect::new(0, 0, cols, rows));
        buffer.set_style(
            buffer.area,
            Style::default()
                .fg(self.config.palette.text)
                .bg(self.config.palette.panel_bg),
        );
        self.hits = ShellHitMap::default();
        let sidebar = if layout.sidebar.width > 0 {
            layout.sidebar
        } else {
            Rect::new(0, 1, cols, rows.saturating_sub(2))
        };
        let valid_navigation_target = self.mode == ClientShellMode::Navigate
            && self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|target| self.navigation_target_valid(target));
        let pending_workspace_highlight =
            self.pending_workspace_highlight.as_ref().filter(|pending| {
                self.mode != ClientShellMode::Navigate
                    && pending.target.endpoint_id == self.active_endpoint_id
                    && self.navigation_target_valid(&pending.target)
            });
        // A resize invalidates pane geometry, not the healthy Local workspace chrome.
        let local_snapshot = self.snapshot.as_deref().filter(|_| {
            self.endpoints.len() == 1
                && !self.sidebar_collapsed
                && layout.sidebar.width > 0
                && self.endpoint_status(&self.active_endpoint_id)
                    == Some(ClientEndpointStatus::Online)
        });
        let search_row = self.sidebar_search_row_shown(layout);
        let mut result_scroll = self.search_result_scroll();
        let (workspace_scroll, agent_scroll) = match result_scroll.as_mut() {
            Some(scroll) => (&mut scroll.spaces, &mut scroll.agents),
            None => (&mut self.workspace_scroll, &mut self.agent_scroll),
        };
        let mut render_state = render::ShellRenderState {
            search: match self.overlay.as_ref() {
                Some(ClientShellOverlay::SidebarSearch(search)) => Some(search),
                _ => None,
            },
            search_row,
            superspaces: self
                .config
                .superspaces
                .shown(!layout.mobile_header.is_empty()),
            machine_diagnostics: &self.machine_diagnostics,
            endpoints: &self.endpoints,
            active_endpoint_id: &self.active_endpoint_id,
            collapsed_endpoints: &self.collapsed_endpoints,
            collapsed_groups: &self.collapsed_groups,
            remote_collapsed_groups: &self.remote_collapsed_groups,
            workspace_scroll,
            agent_scroll,
            tab_scroll: &mut self.tab_scroll,
            reveal_focused_workspace: &mut self.reveal_focused_workspace,
            reveal_focused_tab: &mut self.reveal_focused_tab,
            sidebar_collapsed: false,
            sidebar_section_split: self.sidebar_section_split,
            tab_drag_insert_index: None,
            selected_workspace_id: self
                .navigate_workspace_id
                .as_ref()
                .filter(|_| valid_navigation_target)
                .or_else(|| pending_workspace_highlight.map(|pending| &pending.target)),
            reveal_navigation_workspace: &mut self.reveal_navigation_workspace,
            dragged_workspace_id: None,
            workspace_drop_indicator_row: None,
            tab_bar_notification: None,
            kept_note: None,
        };
        if let Some(snapshot) = local_snapshot {
            render::render_sidebar(
                &mut buffer,
                sidebar,
                snapshot,
                &self.config,
                &mut render_state,
                &mut self.hits,
            );
        } else {
            super::endpoint_sidebar::render_expanded(
                &mut buffer,
                sidebar,
                self.snapshot.as_deref(),
                &self.config,
                &mut render_state,
                &mut self.hits,
            );
        }
        if let (Some(ClientShellOverlay::SidebarSearch(search)), Some(scroll)) =
            (self.overlay.as_mut(), result_scroll)
        {
            search.finish_draw(scroll);
        }
        if !self.config.mouse_capture {
            // The caret of the search field is drawn at its row.
            self.hits = ShellHitMap {
                sidebar_search: self.hits.sidebar_search,
                ..ShellHitMap::default()
            };
        }
        let message = self.endpoint_error.clone().unwrap_or_else(|| {
            let status = self
                .endpoint_status(&self.active_endpoint_id)
                .unwrap_or(ClientEndpointStatus::Connecting);
            let (_, label, _) = endpoint_status_presentation(status, &self.config.palette);
            format!(
                "{}: {label}. Select a connected machine.",
                self.active_endpoint_label()
            )
        });
        let message_area = if layout.sidebar.width > 0 {
            layout.pane_surface
        } else {
            Rect::new(0, 0, cols, 1)
        };
        if local_snapshot.is_none() || self.endpoint_error.is_some() {
            render::put_text(
                &mut buffer,
                message_area.x,
                message_area.y,
                message_area.width,
                &message,
                Style::default().fg(self.config.palette.overlay0),
            );
        }
        render::render_mode_bar(
            &mut buffer,
            Rect::new(0, 0, cols, rows),
            self.mode,
            None,
            self.endpoint_error.as_deref(),
            false,
            &self.config.keybinds,
            &self.config.palette,
        );
        if let Some(notice) = &self.visible_endpoint_notice {
            self.hits.notification_toast = endpoint_notices::render_notice(
                &mut buffer,
                Rect::new(0, 0, cols, rows),
                notice,
                1,
                &self.config.palette,
            );
        }
        let cursor = self.sidebar_search_cursor();
        FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, cursor, &[])
    }

    /// Draws the sidebar and the tab bar, without the panes and without what is
    /// painted over both, and sets where they take clicks.
    pub(super) fn draw_chrome(
        &mut self,
        layout: ClientShellLayout,
        cols: u16,
        rows: u16,
    ) -> Option<Buffer> {
        let valid_navigation_target = self.mode == ClientShellMode::Navigate
            && self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|target| self.navigation_target_valid(target));
        let pending_workspace_highlight =
            self.pending_workspace_highlight.as_ref().filter(|pending| {
                self.mode != ClientShellMode::Navigate
                    && pending.target.endpoint_id == self.active_endpoint_id
                    && self.navigation_target_valid(&pending.target)
            });
        if self.config.follow_workspace && self.mode != ClientShellMode::Navigate {
            self.reveal_focused_workspace = true;
        }
        let snapshot = self.snapshot.as_deref()?;
        if self.last_tab_bar_width != Some(layout.tab_bar.width) {
            self.last_tab_bar_width = Some(layout.tab_bar.width);
            self.reveal_focused_tab = true;
        }
        let tab_drag_insert_index = match &self.chrome_drag {
            Some(ClientChromeDrag::Tab { insert_index, .. }) => *insert_index,
            _ => None,
        };
        let (dragged_workspace_id, workspace_drop_indicator_row) = match &self.chrome_drag {
            Some(ClientChromeDrag::Workspace {
                source_workspace_id,
                target,
            }) => (
                Some(source_workspace_id.as_str()),
                target.as_ref().map(|(_, row)| *row),
            ),
            _ => (None, None),
        };
        let search_row = self.sidebar_search_row_shown(layout);
        let shown_notification = self.visible_notification.as_ref().filter(|notification| {
            self.visible_endpoint_notice.is_none() && !notification.event.is_pane_note()
        });
        let kept_note = self
            .kept_note()
            .filter(|_| shown_notification.is_none() && self.visible_endpoint_notice.is_none());
        let mut result_scroll = self.search_result_scroll();
        let (workspace_scroll, agent_scroll) = match result_scroll.as_mut() {
            Some(scroll) => (&mut scroll.spaces, &mut scroll.agents),
            None => (&mut self.workspace_scroll, &mut self.agent_scroll),
        };
        let mut buffer = Buffer::empty(Rect::new(0, 0, cols, rows));
        self.hits = render::render_shell(
            &mut buffer,
            layout,
            snapshot,
            &self.config,
            render::ShellRenderState {
                search: match self.overlay.as_ref() {
                    Some(ClientShellOverlay::SidebarSearch(search)) => Some(search),
                    _ => None,
                },
                search_row,
                superspaces: self
                    .config
                    .superspaces
                    .shown(!layout.mobile_header.is_empty()),
                machine_diagnostics: &self.machine_diagnostics,
                endpoints: &self.endpoints,
                active_endpoint_id: &self.active_endpoint_id,
                collapsed_endpoints: &self.collapsed_endpoints,
                collapsed_groups: &self.collapsed_groups,
                remote_collapsed_groups: &self.remote_collapsed_groups,
                workspace_scroll,
                agent_scroll,
                tab_scroll: &mut self.tab_scroll,
                reveal_focused_workspace: &mut self.reveal_focused_workspace,
                reveal_focused_tab: &mut self.reveal_focused_tab,
                sidebar_collapsed: self.sidebar_collapsed,
                sidebar_section_split: self.sidebar_section_split,
                tab_drag_insert_index,
                selected_workspace_id: self
                    .navigate_workspace_id
                    .as_ref()
                    .filter(|_| valid_navigation_target)
                    .or_else(|| pending_workspace_highlight.map(|pending| &pending.target)),
                reveal_navigation_workspace: &mut self.reveal_navigation_workspace,
                dragged_workspace_id,
                workspace_drop_indicator_row,
                tab_bar_notification: shown_notification,
                kept_note: kept_note.as_ref().map(|(_, note)| note),
            },
        );
        self.hits.note = kept_note
            .map(|(id, _)| id)
            .or_else(|| self.visible_note())
            .filter(|_| !self.hits.notification_chip.is_empty());
        if let (Some(ClientShellOverlay::SidebarSearch(search)), Some(scroll)) =
            (self.overlay.as_mut(), result_scroll)
        {
            search.finish_draw(scroll);
        }
        Some(buffer)
    }

    pub(crate) fn compose(
        &mut self,
        cols: u16,
        rows: u16,
    ) -> Option<crate::client::frame_output::ComposedFrame> {
        self.drawn_chrome = None;
        self.release_rows();
        self.last_composed_at = Some(std::time::Instant::now());
        self.selection_repaint_deadline = None;
        if self.last_composed_size != Some((cols, rows)) && self.mode == ClientShellMode::Navigate {
            self.reveal_navigation_workspace = true;
            self.reveal_mobile_workspace = true;
        }
        if self
            .last_composed_size
            .is_some_and(|previous| previous != (cols, rows))
        {
            self.arm_pane_labels(false, std::time::Instant::now());
        }
        if matches!(
            self.chrome_drag,
            Some(
                ClientChromeDrag::PaneSplit { .. }
                    | ClientChromeDrag::SidebarWidth
                    | ClientChromeDrag::SidebarSection
            )
        ) {
            self.arm_pane_labels(false, std::time::Instant::now());
        }
        self.last_composed_size = Some((cols, rows));
        self.prepare_sidebar_search(cols, rows);
        let valid_navigation_target = self.mode == ClientShellMode::Navigate
            && self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|target| self.navigation_target_valid(target));
        if self.snapshot.is_none() || self.pane_surface.is_none() {
            return Some(self.compose_unavailable(cols, rows).into());
        }
        // Do not compose a retained surface while waiting for its matching snapshot or
        // connection generation.
        if self.pending_pane_surface.is_some()
            || self.pane_surface_generation != self.active_snapshot_generation
        {
            return None;
        }
        if self.snapshot.as_deref()?.revision != self.pane_surface.as_ref()?.projection_revision {
            return None;
        }
        let layout = self.layout(cols, rows);
        let mut buffer = self.draw_chrome(layout, cols, rows)?;
        let chrome_hits = self.hits.clone();
        let snapshot = self.snapshot.as_deref()?;
        let surface = self.pane_surface.as_ref()?;
        self.hits.panes = surface
            .panes
            .iter()
            .map(|pane| PaneHit {
                rect: Rect::new(
                    layout.pane_surface.x.saturating_add(pane.rect.x),
                    layout.pane_surface.y.saturating_add(pane.rect.y),
                    pane.rect.width,
                    pane.rect.height,
                ),
                inner_rect: Rect::new(
                    layout.pane_surface.x.saturating_add(pane.inner_rect.x),
                    layout.pane_surface.y.saturating_add(pane.inner_rect.y),
                    pane.inner_rect.width,
                    pane.inner_rect.height,
                ),
                scrollbar_rect: pane.scrollbar_rect.map(|rect| {
                    Rect::new(
                        layout.pane_surface.x.saturating_add(rect.x),
                        layout.pane_surface.y.saturating_add(rect.y),
                        rect.width,
                        rect.height,
                    )
                }),
                scroll: pane_scroll(pane),
                pane_id: pane.pane_id.clone(),
                popup: false,
                mouse_reporting: pane.mouse_reporting,
                sgr_pixel_mouse: pane.sgr_pixel_mouse,
                pixel_width: pane.pixel_width,
                pixel_height: pane.pixel_height,
            })
            .collect();
        if self.config.mouse_capture {
            let todos = snapshot
                .resource_facts
                .as_ref()
                .and_then(|facts| facts.pane_todos.as_ref());
            for pane in &surface.panes {
                let rect = Rect::new(
                    layout.pane_surface.x.saturating_add(pane.rect.x),
                    layout.pane_surface.y.saturating_add(pane.rect.y),
                    pane.rect.width,
                    pane.rect.height,
                );
                let corner = crate::ui::pane_corner_for_rect(
                    rect,
                    pane.inner_rect.y > pane.rect.y,
                    todos
                        .and_then(|todos| todos.get(&pane.pane_id))
                        .map(crate::ui::TodoDisplaySummary::from_fact)
                        .unwrap_or_default(),
                    pane_zoom_state(snapshot, &pane.pane_id),
                    pane.focused,
                    self.config.show_pane_todos,
                    &self.config.palette,
                    self.config.todo_color,
                );
                let hit =
                    |control: crate::ui::PaneCornerControl| (control.rect, pane.pane_id.clone());
                self.hits.pane_todos.extend(corner.todos.map(hit));
                self.hits.pane_zooms.extend(corner.zoom.map(hit));
            }
        }
        let topology_signature = pane_surface_topology_signature(surface);
        self.hits.pane_splits = surface
            .splits
            .iter()
            .map(|split| PaneSplitHit {
                direction: split.direction,
                pos: match split.direction {
                    crate::protocol::PaneSurfaceSplitDirection::Horizontal => {
                        layout.pane_surface.x.saturating_add(split.pos)
                    }
                    crate::protocol::PaneSurfaceSplitDirection::Vertical => {
                        layout.pane_surface.y.saturating_add(split.pos)
                    }
                },
                area: Rect::new(
                    layout.pane_surface.x.saturating_add(split.area.x),
                    layout.pane_surface.y.saturating_add(split.area.y),
                    split.area.width,
                    split.area.height,
                ),
                hit_rect: Rect::new(
                    layout.pane_surface.x.saturating_add(split.hit_rect.x),
                    layout.pane_surface.y.saturating_add(split.hit_rect.y),
                    split.hit_rect.width,
                    split.hit_rect.height,
                ),
                path: split.path.clone(),
                topology_signature,
            })
            .collect();
        if !self.config.mouse_capture {
            self.hits.pane_splits.clear();
        }
        let mode_bar_area = if layout.mobile_header.is_empty()
            && self.config.tab_bar_position == TabBarPositionConfig::Bottom
            && !layout.tab_bar.is_empty()
        {
            layout.tab_bar
        } else {
            layout.pane_surface
        };
        let mobile_navigate_panel = !layout.mobile_header.is_empty()
            && self.mode == ClientShellMode::Navigate
            && self.endpoint_error.is_none();
        let mode_bar = if mobile_navigate_panel || self.overlay.is_some() {
            None
        } else {
            render::render_mode_bar(
                &mut buffer,
                mode_bar_area,
                self.mode,
                self.copy_mode.as_ref(),
                self.endpoint_error.as_deref(),
                snapshot.update_available.is_some(),
                &self.config.keybinds,
                &self.config.palette,
            )
        };
        if mode_bar == Some(layout.tab_bar) {
            self.hits.notification_indicator = Rect::default();
            self.hits.todo_board = Rect::default();
            self.hits.work_count = Rect::default();
            self.hits.tabs.clear();
            self.hits.new_tab = Rect::default();
            self.hits.tab_scroll_left = Rect::default();
            self.hits.tab_scroll_right = Rect::default();
        }
        let mut frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
        self.drawn_chrome = mode_bar.is_none().then_some(super::activity::DrawnChrome {
            buffer,
            hits: chrome_hits,
        });
        let mut mode_bar_cells = mode_bar.map(|bar| {
            let start = usize::from(bar.y) * usize::from(frame.width) + usize::from(bar.x);
            frame.cells[start..start + usize::from(bar.width)].to_vec()
        });
        blit_pane_surface(&mut frame, &surface.frame, layout.pane_surface);
        self.dim_old_picture(&mut frame, &[layout.tab_bar, layout.pane_surface]);
        if self.mode != ClientShellMode::Terminal && self.hits.panes.len() > 1 {
            for pane in
                self.hits.panes.iter().filter(|pane| {
                    snapshot.focused_pane_id.as_deref() != Some(pane.pane_id.as_str())
                })
            {
                let inner =
                    pane.inner_rect
                        .intersection(Rect::new(0, 0, frame.width, frame.height));
                for y in inner.y..inner.bottom() {
                    for x in inner.x..inner.right() {
                        frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)]
                            .modifier |= Modifier::DIM.bits();
                    }
                }
            }
        }
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        let mut occlusion = crate::kitty_graphics::surface::Occlusion::default();
        if layout.mobile_header.is_empty()
            && self.config.notification_center_position
                == crate::config::NotificationCenterPositionConfig::BottomRight
            && snapshot
                .resource_facts
                .as_ref()
                .and_then(|facts| facts.notifications.as_ref())
                .is_some()
        {
            let mut composed = frame.to_ratatui_buffer()?;
            if let Some(rect) = super::tab_indicators::paint_floating(
                &mut composed,
                snapshot,
                &self.config,
                &mut self.hits,
            ) {
                occlusion.cover(rect);
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
        }
        if self.mode == ClientShellMode::Terminal
            && !self.pane_labels_visible()
            && self.focused_tab_syncs()
        {
            let mut composed = frame.to_ratatui_buffer()?;
            if let Some(rect) = super::sync_chrome::paint(
                &mut composed,
                mode_bar_area,
                snapshot,
                &self.config.palette,
            ) {
                occlusion.cover(rect);
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
        }
        if self.repeat_window_open() && self.mode == ClientShellMode::Terminal {
            let mut composed = frame.to_ratatui_buffer()?;
            if let Some(rect) = super::repeat_window::paint(
                &mut composed,
                mode_bar_area,
                self.focused_tab_syncs(),
                &self.config.palette,
            ) {
                occlusion.cover(rect);
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
        }
        if self.pane_labels_visible() {
            let mut composed = frame.to_ratatui_buffer()?;
            for rect in super::display_panes::paint(&mut composed, layout, self, snapshot) {
                if !rect
                    .intersection(self.hits.notification_indicator)
                    .is_empty()
                {
                    self.hits.notification_indicator = Rect::default();
                }
                if !rect.intersection(self.hits.todo_board).is_empty() {
                    self.hits.todo_board = Rect::default();
                }
                if !rect.intersection(self.hits.work_count).is_empty() {
                    self.hits.work_count = Rect::default();
                }
                occlusion.cover(rect);
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
            if self.mode == ClientShellMode::Resize {
                // Subsequent selection/popup composition restores this bar:
                // retain the complete fork resize summary, not the base hints.
                mode_bar_cells = mode_bar.map(|bar| {
                    let start = usize::from(bar.y) * usize::from(frame.width) + usize::from(bar.x);
                    frame.cells[start..start + usize::from(bar.width)].to_vec()
                });
            }
        }
        let has_selection = self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.is_visible());
        let has_search = self
            .copy_mode
            .as_ref()
            .is_some_and(|copy_mode| !copy_mode.search_matches.is_empty());
        if has_selection || has_search {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            for hit in &self.hits.panes {
                self.paint_text_marks(&mut composed, hit, &mut occlusion);
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        self.render_link_hover(&mut frame, &mut occlusion);
        if self.mode == ClientShellMode::Copy {
            frame.cursor = None;
            for hit in &self.hits.panes {
                self.paint_copy_cursor(&mut frame, hit, &mut occlusion)?;
            }
        }
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        self.hits.notification_toast = Rect::default();
        let has_config_diagnostic = self.config_diagnostic.is_some();
        // Bottom edge of the banners drawn from the frame's top; cards anchored to the
        // pane surface only step down by the rows these take from it.
        let mut banner_bottom = 0u16;
        let active_lifecycle = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
            .map(|endpoint| {
                // The note over the pane says it, once it is long enough to be said.
                let quiet = layout.mobile_header.is_empty()
                    && (endpoint.presence().looks_online() || self.pane_note_shown());
                (endpoint, quiet)
            })
            .filter(|(endpoint, quiet)| endpoint.status != ClientEndpointStatus::Online && !quiet)
            .map(|(endpoint, _)| (endpoint.label.clone(), endpoint.status));
        if has_config_diagnostic
            || active_lifecycle.is_some()
            || self.visible_endpoint_notice.is_some()
            || self.visible_notification.is_some()
        {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            if let Some(diagnostic) = self.config_diagnostic.as_deref() {
                let diagnostic_area = if layout.mobile_header.is_empty() {
                    Rect::new(0, 0, cols, rows)
                } else {
                    layout.pane_surface
                };
                let rendered = crate::ui::render_config_diagnostic_buffer(
                    &mut composed,
                    diagnostic_area,
                    diagnostic,
                    &self.config.palette,
                    |rect| occlusion.cover(rect),
                );
                banner_bottom = diagnostic_area.y.saturating_add(rendered);
            }
            let lifecycle_offset = active_lifecycle.as_ref().map_or(0, |(label, status)| {
                banner_bottom = banner_bottom
                    .max(u16::from(has_config_diagnostic) + layout.mobile_header.height + 1);
                occlusion.cover(endpoint_notices::render_lifecycle_banner(
                    &mut composed,
                    Rect::new(0, 0, cols, rows),
                    label,
                    *status,
                    u16::from(has_config_diagnostic) + layout.mobile_header.height,
                    &self.config.palette,
                ));
                1
            });
            let pane_rows = layout.pane_surface;
            let card_offset = banner_overlap(banner_bottom, pane_rows);
            if let Some(notice) = self.visible_endpoint_notice.as_ref() {
                self.hits.notification_toast = if layout.mobile_header.is_empty() {
                    endpoint_notices::render_notice(
                        &mut composed,
                        if pane_rows.is_empty() {
                            Rect::new(0, 0, cols, rows)
                        } else {
                            Rect::new(0, pane_rows.y, cols, pane_rows.height)
                        },
                        notice,
                        card_offset,
                        &self.config.palette,
                    )
                } else {
                    endpoint_notices::render_mobile_banner(
                        &mut composed,
                        Rect::new(0, 0, cols, rows),
                        notice,
                        has_config_diagnostic || lifecycle_offset > 0,
                        &self.config.palette,
                    )
                };
            } else if let Some(notification) = self.visible_notification.as_ref() {
                // The bar shows it as a chip: the card stays away and the chip takes the click.
                let chip = self.hits.notification_chip;
                self.hits.notification_toast = if self.config.herdr_toast.in_tab_bar
                    && layout.mobile_header.is_empty()
                    && !chip.is_empty()
                {
                    chip
                } else if layout.mobile_header.is_empty() {
                    notifications::render_visible_notification_for_source(
                        &mut composed,
                        Rect::new(0, 0, cols, rows),
                        layout.pane_surface,
                        (notification.endpoint_id == self.active_endpoint_id)
                            .then(|| {
                                notification.event.pane_id.as_deref().and_then(|id| {
                                    self.hits
                                        .panes
                                        .iter()
                                        .find(|pane| pane.pane_id == id)
                                        .map(|pane| pane.inner_rect)
                                })
                            })
                            .flatten(),
                        notification,
                        &self.config,
                        card_offset,
                    )
                } else {
                    notifications::render_mobile_notification_banner(
                        &mut composed,
                        Rect::new(0, 0, cols, rows),
                        notification,
                        has_config_diagnostic || lifecycle_offset > 0,
                        &self.config.palette,
                    )
                };
            }
            occlusion.cover(self.hits.notification_toast);
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        self.hits.popup = None;
        if let Some(popup) = surface.popup.as_deref() {
            let width = popup.width.map(client_popup_size);
            let height = popup.height.map(client_popup_size);
            if let Some(geometry) =
                crate::popup_size::resolve_popup_geometry(width, height, layout.pane_surface)
            {
                occlusion.start_popup(geometry.outer);
                let mut composed = frame.to_ratatui_buffer()?;
                let block = ratatui::widgets::Block::default()
                    .borders(ratatui::widgets::Borders::ALL)
                    .border_style(ratatui::style::Style::default().fg(self.config.palette.accent))
                    .title(popup.title.clone())
                    .style(ratatui::style::Style::default().bg(self.config.palette.panel_bg));
                ratatui::widgets::Widget::render(
                    ratatui::widgets::Clear,
                    geometry.outer,
                    &mut composed,
                );
                ratatui::widgets::Widget::render(block, geometry.outer, &mut composed);
                frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
                blit_pane_surface(&mut frame, &popup.frame, geometry.inner);
                self.dim_old_picture(&mut frame, &[geometry.outer]);
                self.hits.popup = Some(PaneHit {
                    rect: geometry.outer,
                    inner_rect: geometry.inner,
                    scrollbar_rect: None,
                    scroll: self.popup_pane.as_ref().and_then(pane_scroll),
                    pane_id: popup.terminal_id.clone(),
                    popup: true,
                    mouse_reporting: popup.mouse_reporting,
                    sgr_pixel_mouse: popup.sgr_pixel_mouse,
                    pixel_width: popup.pixel_width,
                    pixel_height: popup.pixel_height,
                });
                if let Some(hit) = &self.hits.popup {
                    if has_selection || has_search {
                        let cursor = frame.cursor.clone();
                        let mut composed = frame.to_ratatui_buffer()?;
                        self.paint_text_marks(&mut composed, hit, &mut occlusion);
                        frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
                    }
                    if self.mode == ClientShellMode::Copy {
                        frame.cursor = None;
                        self.paint_copy_cursor(&mut frame, hit, &mut occlusion)?;
                    }
                }
            }
        }
        // After the popup, which would hide it.
        if let Some(feedback) = self.copy_feedback.as_ref() {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            let base_offset = banner_overlap(banner_bottom, layout.pane_surface);
            let feedback_area = if layout.mobile_header.is_empty() {
                layout.pane_surface
            } else {
                Rect::new(0, 0, cols, rows)
            };
            let offset = crate::ui::copy_feedback_offset_for_toast(
                feedback_area,
                feedback,
                base_offset,
                self.config.clipboard_toast_position,
                self.hits.notification_toast,
            );
            let drawn = if self.config.clipboard_toast_position
                == crate::config::ToastClipboardPosition::Pane
            {
                crate::ui::render_copy_feedback_buffer_for_source(
                    &mut composed,
                    feedback_area,
                    self.copy_feedback_pane(),
                    feedback,
                    offset,
                    self.config.clipboard_toast_position,
                    &self.config.palette,
                )
            } else {
                crate::ui::render_copy_feedback_buffer(
                    &mut composed,
                    feedback_area,
                    feedback,
                    offset,
                    self.config.clipboard_toast_position,
                    &self.config.palette,
                )
            };
            occlusion.cover(drawn);
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        if self.pane_note_drawn() {
            let mut composed = frame.to_ratatui_buffer()?;
            let mut cursor = frame.cursor.take();
            if let Some(rect) = self.paint_pane_note(&mut composed, layout.pane_surface) {
                occlusion.cover(rect);
                self.hits.pane_note = rect;
                cursor = cursor.filter(|cursor| !contains(rect, (cursor.x, cursor.y)));
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        if !layout.mobile_header.is_empty()
            && self.mode == ClientShellMode::Navigate
            && self.overlay.is_none()
        {
            let mut composed = frame.to_ratatui_buffer()?;
            occlusion.cover(composed.area);
            super::mobile::render_mobile_switcher(
                &mut composed,
                Rect::new(0, 0, cols, rows),
                snapshot,
                &self.endpoints,
                &self.active_endpoint_id,
                &self.config,
                self.navigate_workspace_id
                    .as_ref()
                    .filter(|_| valid_navigation_target),
                &mut self.mobile_switcher_scroll,
                &mut self.reveal_mobile_workspace,
                &mut self.hits,
            );
            if let Some((label, status)) = active_lifecycle.as_ref() {
                let _ = endpoint_notices::render_lifecycle_banner(
                    &mut composed,
                    Rect::new(0, 0, cols, rows),
                    label,
                    *status,
                    2,
                    &self.config.palette,
                );
            }
            if let Some(notice) = self.visible_endpoint_notice.as_ref() {
                self.hits.notification_toast = endpoint_notices::render_mobile_banner(
                    &mut composed,
                    Rect::new(0, 0, cols, rows),
                    notice,
                    active_lifecycle.is_some(),
                    &self.config.palette,
                );
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
            self.hits.panes.clear();
            self.hits.pane_splits.clear();
            self.hits.popup = None;
        }
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        if let Some(bar) = mode_bar {
            occlusion.cover(bar);
        }
        // The sidebar has drawn the search field, and the panes stay as they are.
        if let Some(overlay) = self
            .overlay
            .as_ref()
            .filter(|overlay| !matches!(overlay, ClientShellOverlay::SidebarSearch(_)))
        {
            let mut composed = frame.to_ratatui_buffer()?;
            let cursor = if let ClientShellOverlay::ContextMenu(menu) = overlay {
                let rendered =
                    render::render_context_menu(&mut composed, menu, &self.config.palette)?;
                occlusion.cover(rendered.area);
                self.hits.context_menu_rows = rendered.menu_rows;
                None
            } else if let ClientShellOverlay::NotificationCenter(center) = overlay {
                let now_unix = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.as_secs());
                let rendered = super::notification_center::render_notification_center(
                    &mut composed,
                    center,
                    self.snapshot.as_deref(),
                    layout.tab_bar,
                    self.hits.notification_indicator,
                    self.config.notification_center_position,
                    now_unix,
                    &self.config.palette,
                );
                if let Some(rendered) = rendered.as_ref() {
                    occlusion.cover(rendered.outer);
                }
                self.hits.notification_center = rendered;
                None
            } else if let ClientShellOverlay::TodoPanel(panel) = overlay {
                // The panel hangs from its pane, so it is drawn against the
                // pane's rect rather than centred like the other overlays.
                let anchor = self
                    .hits
                    .panes
                    .iter()
                    .find(|pane| pane.pane_id == panel.pane_id)
                    .map_or(layout.pane_surface, |pane| pane.rect);
                let rendered = super::todo_panel::render_todo_panel(
                    &mut composed,
                    panel,
                    anchor,
                    self.config.todo_color,
                    &self.config.palette,
                );
                if let Some(rendered) = rendered.as_ref() {
                    occlusion.cover(rendered.outer);
                }
                self.hits.todo_panel = rendered;
                None
            } else if let ClientShellOverlay::TodoEdit(edit) = overlay {
                let rendered = super::todo_edit::render_todo_edit(
                    &mut composed,
                    edit,
                    self.config.todo_color,
                    &self.config.palette,
                );
                if let Some(rendered) = rendered.as_ref() {
                    occlusion.cover(rendered.popup);
                }
                self.hits.todo_edit = rendered;
                None
            } else if let ClientShellOverlay::TodoBoard(board) = overlay {
                let rendered = super::todo_board::render_todo_board(
                    &mut composed,
                    board,
                    self.config.todo_color,
                    &self.config.palette,
                );
                let cursor = rendered.as_ref().and_then(|(_, cursor)| cursor.clone());
                if let Some((layout, _)) = rendered.as_ref() {
                    occlusion.cover(layout.outer);
                }
                self.hits.todo_board_layout = rendered.map(|(layout, _)| layout);
                cursor
            } else if let ClientShellOverlay::MovePicker(picker) = overlay {
                let rendered =
                    super::move_picker::render_move_picker(&mut composed, picker, &self.config);
                let cursor = rendered.as_ref().and_then(|(_, cursor)| cursor.clone());
                if let Some((layout, _)) = rendered.as_ref() {
                    occlusion.cover(layout.outer);
                }
                self.hits.move_picker = rendered.map(|(layout, _)| layout);
                cursor
            } else if let ClientShellOverlay::WorkPanel(panel) = overlay {
                let rendered = super::work_panel::render_work_panel(
                    &mut composed,
                    panel,
                    &self.config.palette,
                );
                if let Some(layout) = rendered.as_ref() {
                    occlusion.cover(layout.outer);
                }
                self.hits.work_panel = rendered;
                None
            } else if let ClientShellOverlay::Palette(palette) = overlay {
                let rendered = super::palette::render_palette(&mut composed, palette, &self.config);
                let cursor = rendered.as_ref().and_then(|(_, cursor)| cursor.clone());
                if let Some((layout, _)) = rendered.as_ref() {
                    occlusion.cover(layout.outer);
                }
                self.hits.palette = rendered.map(|(layout, _)| layout);
                cursor
            } else if let ClientShellOverlay::SuperspacePicker(picker) = overlay {
                let rendered = super::superspaces::picker::render(
                    &mut composed,
                    picker,
                    self.superspace_before().as_ref(),
                    &self.endpoints,
                    &self.active_endpoint_id,
                    &self.config,
                );
                let (hits, cursor) = rendered.unzip();
                if let Some(hits) = hits.as_ref() {
                    occlusion.cover(hits.outer);
                }
                self.hits.superspace_picker = hits.unwrap_or_default();
                cursor
            } else if let ClientShellOverlay::GlobalMenu(menu) = overlay {
                let rendered = render::render_global_menu(
                    &mut composed,
                    self.hits.global_launcher,
                    menu,
                    snapshot,
                    &self.config,
                )?;
                occlusion.cover(rendered.area);
                self.hits.global_menu_rows = rendered.menu_rows;
                None
            } else {
                let rendered = render::render_client_overlay(
                    &mut composed,
                    overlay,
                    snapshot,
                    &self.endpoints,
                    &self.active_endpoint_id,
                    &self.config.keybinds,
                    &self.config.palette,
                    &self.config,
                    layout.pane_surface,
                )?;
                occlusion.cover(rendered.area);
                self.hits.overlay_primary = rendered.primary;
                self.hits.overlay_clear = rendered.clear;
                self.hits.overlay_cancel = rendered.cancel;
                self.hits.appearance_popup = rendered.appearance_popup;
                self.hits.appearance_save = rendered.appearance_save;
                self.hits.appearance_swatches = rendered.appearance_swatches;
                self.hits.appearance_glyphs = rendered.appearance_glyphs;
                self.hits.appearance_grid = rendered.appearance_grid;
                self.hits.navigator_popup = rendered.navigator_popup;
                self.hits.navigator_search = rendered.navigator_search;
                self.hits.navigator_rows = rendered.navigator_rows;
                self.hits.navigator_scrollbar = rendered.navigator_scrollbar;
                self.hits.navigator_scroll_metrics = rendered.navigator_scroll_metrics;
                self.hits.worktree_search = rendered.worktree_search;
                self.hits.worktree_rows = rendered.worktree_rows;
                self.hits.add_machine = rendered.add_machine;
                self.hits.group_form = rendered.group_form;
                self.hits.help_popup = rendered.help_popup;
                self.hits.help_scrollbar = rendered.help_scrollbar;
                self.hits.help_scroll_metrics = rendered.help_scroll_metrics;
                self.hits.help_max_scroll = rendered.help_max_scroll;
                self.hits.settings_popup = rendered.settings_popup;
                self.hits.settings_tabs = rendered.settings_tabs;
                self.hits.settings_choices = rendered.settings_choices;
                self.hits.product_announcement_scrollbar = rendered.product_announcement_scrollbar;
                self.hits.product_announcement_scroll_metrics =
                    rendered.product_announcement_scroll_metrics;
                self.hits.product_announcement_max_scroll =
                    rendered.product_announcement_max_scroll;
                self.hits.release_notes_scrollbar = rendered.release_notes_scrollbar;
                self.hits.release_notes_scroll_metrics = rendered.release_notes_scroll_metrics;
                self.hits.release_notes_max_scroll = rendered.release_notes_max_scroll;
                rendered.cursor
            };
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
            help.scroll = help.scroll.min(self.hits.help_max_scroll);
        }
        if let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.as_mut() {
            picker.sync_grid_view(&self.hits.appearance_grid);
        }
        if let Some(ClientShellOverlay::ProductAnnouncement(announcement)) = self.overlay.as_mut() {
            announcement.scroll = announcement
                .scroll
                .min(u16::try_from(self.hits.product_announcement_max_scroll).unwrap_or(u16::MAX));
        }
        if let Some(ClientShellOverlay::ReleaseNotes(notes)) = self.overlay.as_mut() {
            notes.scroll = notes
                .scroll
                .min(u16::try_from(self.hits.release_notes_max_scroll).unwrap_or(u16::MAX));
        }
        if self.endpoint_status(&self.active_endpoint_id) != Some(ClientEndpointStatus::Online) {
            frame.cursor = None;
            self.hits.panes.clear();
            self.hits.pane_splits.clear();
            self.hits.popup = None;
        }
        if self.sidebar_search().is_some() {
            frame.cursor = self.sidebar_search_cursor();
        }
        let graphics = self.compose_graphics(layout, &occlusion);
        Some(crate::client::frame_output::ComposedFrame { frame, graphics })
    }
}

fn pane_scroll(pane: &crate::protocol::PaneSurfacePane) -> Option<crate::pane::ScrollMetrics> {
    let count = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
    pane.scroll.map(|metrics| crate::pane::ScrollMetrics {
        offset_from_bottom: count(metrics.offset_from_bottom),
        max_offset_from_bottom: count(metrics.max_offset_from_bottom),
        viewport_rows: count(metrics.viewport_rows),
    })
}

impl ClientShellState {
    /// The marked text and the search hits over a pane or the popup.
    fn paint_text_marks(
        &self,
        composed: &mut Buffer,
        hit: &PaneHit,
        occlusion: &mut crate::kitty_graphics::surface::Occlusion,
    ) {
        let copy_surface_coherent = client_copy_surface_coherent(self.copy_mode.as_ref(), hit);
        if copy_surface_coherent {
            render_client_copy_search_highlights(
                composed,
                self.copy_mode.as_ref(),
                hit,
                &self.config.palette,
                false,
                occlusion,
            );
        }
        let selection_is_stale_copy_projection = !copy_surface_coherent
            && self.copy_mode.as_ref().is_some_and(|copy_mode| {
                copy_mode.pane_id == hit.pane_id
                    && self
                        .selection
                        .as_ref()
                        .is_some_and(|selection| selection.pane_id == hit.pane_id)
            });
        if !selection_is_stale_copy_projection {
            if let Some(selection) = self.selection.as_ref().filter(|s| s.pane_id == hit.pane_id) {
                for rect in selection.visible_rects(hit.inner_rect, hit.scroll) {
                    occlusion.cover(rect);
                }
            }
            crate::ui::render_selection_highlight(
                self.selection.as_ref(),
                composed,
                &hit.pane_id,
                hit.inner_rect,
                hit.scroll,
                &self.config.palette,
                crate::terminal_theme::TerminalTheme {
                    background: self.host_theme.background,
                    ..Default::default()
                },
            );
        }
        if copy_surface_coherent {
            render_client_copy_search_highlights(
                composed,
                self.copy_mode.as_ref(),
                hit,
                &self.config.palette,
                true,
                occlusion,
            );
        }
    }

    /// The cursor of copy mode, when `hit` is what it reads.
    fn paint_copy_cursor(
        &self,
        frame: &mut FrameData,
        hit: &PaneHit,
        occlusion: &mut crate::kitty_graphics::surface::Occlusion,
    ) -> Option<()> {
        let Some(copy_mode) = self.copy_mode.as_ref().filter(|copy_mode| {
            hit.pane_id == copy_mode.pane_id && client_copy_surface_coherent(Some(copy_mode), hit)
        }) else {
            return Some(());
        };
        let viewport_top = copy_mode
            .max_offset_from_bottom
            .saturating_sub(copy_mode.offset_from_bottom)
            .min(u32::MAX as usize) as u32;
        let viewport_row = copy_mode.cursor.row.saturating_sub(viewport_top);
        let x = hit.inner_rect.x.saturating_add(copy_mode.cursor.col);
        let y = hit.inner_rect.y.saturating_add(viewport_row as u16);
        if viewport_row < u32::from(hit.inner_rect.height)
            && copy_mode.cursor.col < hit.inner_rect.width
            && x < frame.width
            && y < frame.height
        {
            let mut composed = frame.to_ratatui_buffer()?;
            occlusion.cover(Rect::new(x, y, 1, 1));
            composed[(x, y)].set_style(
                Style::default()
                    .fg(match self.config.palette.panel_bg {
                        ratatui::style::Color::Reset => self.config.palette.surface_dim,
                        color => color,
                    })
                    .bg(self.config.palette.accent)
                    .add_modifier(Modifier::BOLD),
            );
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
        }
        Some(())
    }
}

fn client_copy_surface_coherent(copy_mode: Option<&ClientCopyModeState>, hit: &PaneHit) -> bool {
    copy_mode
        .filter(|copy_mode| copy_mode.pane_id == hit.pane_id)
        .is_none_or(|copy_mode| {
            copy_mode.geometry == (hit.inner_rect.width, hit.inner_rect.height)
                && hit.scroll.is_some_and(|scroll| {
                    scroll.offset_from_bottom == copy_mode.offset_from_bottom
                        && scroll.max_offset_from_bottom == copy_mode.max_offset_from_bottom
                })
        })
}

fn render_client_copy_search_highlights(
    buffer: &mut Buffer,
    copy_mode: Option<&ClientCopyModeState>,
    hit: &PaneHit,
    palette: &Palette,
    current_only: bool,
    occlusion: &mut crate::kitty_graphics::surface::Occlusion,
) {
    let Some(copy_mode) = copy_mode.filter(|copy_mode| copy_mode.pane_id == hit.pane_id) else {
        return;
    };
    if hit.inner_rect.is_empty() {
        return;
    }
    let top = copy_mode
        .max_offset_from_bottom
        .saturating_sub(copy_mode.offset_from_bottom)
        .min(u32::MAX as usize) as u32;
    let bottom = top.saturating_add(u32::from(hit.inner_rect.height.saturating_sub(1)));
    let style = if current_only {
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.text).bg(palette.surface1)
    };
    for (index, text_match) in copy_mode.search_matches.iter().enumerate() {
        if (copy_mode.search_current == Some(index)) != current_only
            || text_match.end.row < top
            || text_match.start.row > bottom
        {
            continue;
        }
        let start_row = text_match.start.row.max(top);
        let end_row = text_match.end.row.min(bottom);
        for absolute_row in start_row..=end_row {
            let viewport_row = absolute_row.saturating_sub(top) as u16;
            let start_col = if absolute_row == text_match.start.row {
                text_match.start.col
            } else {
                0
            };
            let end_col = if absolute_row == text_match.end.row {
                text_match.end.col
            } else {
                hit.inner_rect.width.saturating_sub(1)
            };
            let end_col = end_col.min(hit.inner_rect.width.saturating_sub(1));
            occlusion.cover(Rect::new(
                hit.inner_rect.x.saturating_add(start_col),
                hit.inner_rect.y.saturating_add(viewport_row),
                end_col.saturating_add(1).saturating_sub(start_col),
                1,
            ));
            for col in start_col..=end_col {
                buffer[(
                    hit.inner_rect.x.saturating_add(col),
                    hit.inner_rect.y.saturating_add(viewport_row),
                )]
                    .set_style(style);
            }
        }
    }
}

fn client_popup_size(size: crate::protocol::ClientShellPopupSize) -> crate::popup_size::PopupSize {
    match size {
        crate::protocol::ClientShellPopupSize::Cells(cells) => {
            crate::popup_size::PopupSize::Cells(cells)
        }
        crate::protocol::ClientShellPopupSize::Percent(percent) => {
            crate::popup_size::PopupSize::Percent(percent)
        }
    }
}

/// Rows of the pane surface that the top banners cover (the tab row above it is not counted).
fn banner_overlap(banner_bottom: u16, pane_surface: Rect) -> u16 {
    banner_bottom.saturating_sub(if pane_surface.is_empty() {
        0
    } else {
        pane_surface.y
    })
}

/// The zoom button's state for `pane_id`, from its tab in the snapshot.
fn pane_zoom_state(snapshot: &ClientShellSnapshot, pane_id: &str) -> crate::ui::PaneZoomState {
    let tab_of = |pane_id: &str| {
        let pane = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id)?;
        snapshot.tabs.iter().find(|tab| tab.tab_id == pane.tab_id)
    };
    tab_of(pane_id).map_or(crate::ui::PaneZoomState::Alone, |tab| {
        let panes = snapshot
            .panes
            .iter()
            .filter(|pane| pane.tab_id == tab.tab_id)
            .count();
        crate::ui::PaneZoomState::new(tab.zoomed, panes)
    })
}
