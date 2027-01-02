use ratatui::layout::Rect;

use crate::app;
use crate::protocol::{self, FrameData};

/// A view's binding revision for the snapshot (fork issue 317 M2), `None`
/// in a primary server.
#[cfg(unix)]
fn view_binding(app: &app::App) -> Option<u64> {
    app.view_binding_revision()
}

#[cfg(not(unix))]
fn view_binding(_app: &app::App) -> Option<u64> {
    None
}

#[cfg(test)]
pub(crate) fn snapshot(
    app: &app::App,
    boot_id: &str,
    revision: u64,
    config_diagnostic: Option<&str>,
    location: Option<&crate::server::clients::ClientShellLocation>,
) -> protocol::ClientShellSnapshot {
    snapshot_with_completions(app, boot_id, revision, config_diagnostic, location).0
}

/// The repository of each agent that works in a linked worktree, by its folder.
fn repositories_of(
    app: &app::App,
    agents: &[protocol::ClientShellAgent],
    panes: &[protocol::ClientShellPane],
) -> std::collections::BTreeMap<String, String> {
    let agents = agents.iter().map(|agent| agent.pane_id.as_str());
    let agents = agents.collect::<std::collections::HashSet<_>>();
    let panes = panes
        .iter()
        .filter(|pane| agents.contains(pane.pane_id.as_str()));
    let folders = panes.filter_map(|pane| pane.cwd.as_deref());
    let linked = folders.filter_map(|folder| {
        let repository = app.agent_repositories.of(folder)?;
        Some((folder.to_owned(), repository.to_owned()))
    });
    linked.collect()
}

pub(super) fn snapshot_with_completions(
    app: &app::App,
    boot_id: &str,
    revision: u64,
    config_diagnostic: Option<&str>,
    location: Option<&crate::server::clients::ClientShellLocation>,
) -> (
    protocol::ClientShellSnapshot,
    protocol::endpoint::EndpointAgentCompletions,
) {
    let snapshot = app.session_metadata_snapshot();
    let completions = protocol::endpoint::EndpointAgentCompletions {
        boot_id: boot_id.to_owned(),
        revision,
        completions: snapshot
            .agents
            .iter()
            .filter_map(|agent| agent.completion_seq.map(|seq| (agent.pane_id.clone(), seq)))
            .collect(),
    };
    let focused_workspace_id = location
        .and_then(|location| location.focused_workspace_id.clone())
        .or_else(|| snapshot.focused_workspace_id.clone());
    let focused_tab_id = location
        .and_then(|location| location.focused_tab_id().map(str::to_owned))
        .or_else(|| snapshot.focused_tab_id.clone());
    let focused_pane_id = focused_tab_id
        .as_deref()
        .and_then(|tab_id| app.parse_tab_id(tab_id))
        .and_then(|(workspace_index, tab_index)| {
            let pane_id = app
                .state
                .workspaces
                .get(workspace_index)?
                .tabs
                .get(tab_index)?
                .layout
                .focused();
            app.public_pane_id(workspace_index, pane_id)
        })
        .or_else(|| snapshot.focused_pane_id.clone());
    let workspaces = snapshot
        .workspaces
        .into_iter()
        .zip(&app.state.workspaces)
        .enumerate()
        .map(|(workspace_index, (workspace, state))| {
            let mut tokens = workspace.tokens.into_iter().collect::<Vec<_>>();
            tokens.sort_by(|left, right| left.0.cmp(&right.0));
            let workspace_id = workspace.workspace_id;
            let active_tab_id = location
                .and_then(|location| location.active_tab_ids.get(&workspace_id))
                .cloned()
                .unwrap_or(workspace.active_tab_id);
            let active_tab_index =
                app.parse_tab_id(&active_tab_id)
                    .and_then(|(tab_workspace_index, tab_index)| {
                        (tab_workspace_index == workspace_index).then_some(tab_index)
                    });
            protocol::ClientShellWorkspace {
                focused: focused_workspace_id.as_deref() == Some(workspace_id.as_str()),
                workspace_id,
                active_tab_id,
                new_workspace_cwd: app
                    .resolved_new_workspace_cwd_from_tab(workspace_index, active_tab_index)
                    .display()
                    .to_string(),
                number: workspace.number,
                label: workspace.label,
                custom_label: state.custom_name.is_some(),
                branch: state.cached_git_branch.clone(),
                git_ahead_behind: state.git_ahead_behind(),
                tokens,
                worktree: workspace
                    .worktree
                    .map(|worktree| protocol::ClientShellWorktree {
                        key: worktree.repo_key,
                        label: worktree.repo_name,
                        is_linked_worktree: worktree.is_linked_worktree,
                    }),
                agent_status: workspace.agent_status,
            }
        })
        .collect();
    let tabs = snapshot
        .tabs
        .into_iter()
        .zip(
            app.state
                .workspaces
                .iter()
                .flat_map(|workspace| workspace.tabs.iter()),
        )
        .map(|(tab, state)| {
            let tab_id = tab.tab_id;
            protocol::ClientShellTab {
                focused: focused_tab_id.as_deref() == Some(tab_id.as_str()),
                tab_id,
                workspace_id: tab.workspace_id,
                number: tab.number,
                label: tab.label,
                custom_label: !state.is_auto_named(),
                zoomed: state.zoomed,
                agent_status: tab.agent_status,
            }
        })
        .collect();
    let panes: Vec<protocol::ClientShellPane> = snapshot
        .panes
        .into_iter()
        .map(|pane| {
            let pane_id = pane.pane_id;
            let focused = focused_pane_id.as_deref() == Some(pane_id.as_str());
            let right_click_passthrough = app
                .parse_pane_id(&pane_id)
                .and_then(|(workspace_index, pane_id)| {
                    app.state
                        .workspaces
                        .get(workspace_index)?
                        .pane_state(pane_id)
                })
                .is_some_and(|pane| pane.right_click_passthrough);
            protocol::ClientShellPane {
                pane_id,
                workspace_id: pane.workspace_id,
                tab_id: pane.tab_id,
                label: pane.label,
                cwd: pane.cwd,
                foreground_cwd: pane.foreground_cwd,
                focused,
                right_click_passthrough,
            }
        })
        .collect();
    let agents = snapshot
        .agents
        .into_iter()
        .map(|agent| {
            let pane_id = agent.pane_id;
            let focused = focused_pane_id.as_deref() == Some(pane_id.as_str());
            let mut state_labels = agent.state_labels.into_iter().collect::<Vec<_>>();
            state_labels.sort_by(|left, right| left.0.cmp(&right.0));
            let mut tokens = agent.tokens.into_iter().collect::<Vec<_>>();
            tokens.sort_by(|left, right| left.0.cmp(&right.0));
            protocol::ClientShellAgent {
                pane_id,
                workspace_id: agent.workspace_id,
                tab_id: agent.tab_id,
                name: agent.name,
                display_agent: agent.display_agent,
                agent: agent.agent,
                title: agent.title,
                terminal_title: agent.terminal_title,
                terminal_title_stripped: agent.terminal_title_stripped,
                agent_status: agent.agent_status,
                state_change_seq: agent.state_change_seq,
                state_labels,
                tokens,
                focused,
            }
        })
        .collect();

    let agent_view_label = app
        .state
        .agent_view_override
        .as_ref()
        .map(|view| view.label.clone().unwrap_or_else(|| "filtered".to_owned()));
    let agent_order = crate::ui::agent_panel_entries_from(&app.state, &app.terminal_runtimes)
        .into_iter()
        .filter_map(|entry| app.public_pane_id(entry.ws_idx, entry.pane_id))
        .collect();

    let zoomed = focused_tab_id
        .as_deref()
        .and_then(|tab_id| app.parse_tab_id(tab_id))
        .and_then(|(workspace_index, tab_index)| {
            app.state
                .workspaces
                .get(workspace_index)?
                .tabs
                .get(tab_index)
        })
        .is_some_and(|tab| tab.zoomed);
    let mut tab_bar_right = Vec::new();
    let mut tab_bar_styles = Vec::new();
    let chip = app.state.tab_bar_chip.as_ref();
    let mut tab_bar_notification = None;
    for (index, segment) in app.state.tab_bar_right.iter().enumerate() {
        let (value, accent) = match segment {
            // No segment: old clients see nothing. A client that knows the fact draws
            // its visible notification at this position (fork issue 509).
            crate::app::state::TabBarStatusSegment::Notification => {
                if tab_bar_notification.is_none() {
                    let style = app.state.tab_bar_right_styles.get(index);
                    tab_bar_notification = Some(protocol::ClientTabBarNotification {
                        position: tab_bar_right.len(),
                        style: protocol::ClientTabBarStyle {
                            fg: style.and_then(|style| style.fg.clone()),
                            bg: style.and_then(|style| style.bg.clone()),
                            italic: style.is_some_and(|style| style.italic),
                            icon: style.and_then(|style| style.icon.clone()),
                            value_fg: style.and_then(|style| style.value_fg.clone()),
                            kind: None,
                        },
                    });
                }
                continue;
            }
            crate::app::state::TabBarStatusSegment::Zoom if zoomed => ("ZOOM", true),
            crate::app::state::TabBarStatusSegment::Text(Some(text)) if !text.is_empty() => {
                (text.as_str(), false)
            }
            crate::app::state::TabBarStatusSegment::Zoom
            | crate::app::state::TabBarStatusSegment::Text(_) => continue,
        };
        let style = app.state.tab_bar_right_styles.get(index);
        // The icon is part of the text, so a client that knows nothing of
        // styles still shows it.
        let text = match style.and_then(|style| style.icon.as_deref()) {
            // Two spaces: Nerd Font icons draw wider than the one cell they count as and
            // swallow a single space (ac, fork issue 504).
            Some(icon) => format!("{icon}  {value}"),
            None => value.to_owned(),
        };
        tab_bar_right.push(protocol::ClientShellTabStatusSegment { text, accent });
        tab_bar_styles.push(protocol::ClientTabBarStyle {
            fg: style.and_then(|style| style.fg.clone()),
            bg: style.and_then(|style| style.bg.clone()),
            italic: style.is_some_and(|style| style.italic),
            // Only the chip look draws the icon apart; old clients and the
            // pill look keep the folded text.
            icon: style
                .filter(|_| chip.is_some())
                .and_then(|style| style.icon.clone()),
            value_fg: style
                .filter(|_| chip.is_some())
                .and_then(|style| style.value_fg.clone()),
            kind: style
                .map(|style| style.kind)
                .filter(|kind| !kind.is_empty())
                .map(str::to_owned),
        });
    }
    let tab_bar_styles = tab_bar_styles
        .iter()
        .any(|style| {
            style.fg.is_some()
                || style.bg.is_some()
                || style.italic
                || style.icon.is_some()
                || style.value_fg.is_some()
                || style.kind.is_some()
        })
        .then_some(tab_bar_styles);
    let tab_bar_look = chip.map(|chip| protocol::ClientTabBarLook {
        look: "chip".to_owned(),
        value_bg: Some(chip.value_bg.clone()),
        value_fg: Some(chip.value_fg.clone()),
    });

    let product_announcement = app.state.product_announcement.as_ref().map(|announcement| {
        protocol::ClientShellProductAnnouncement {
            version: announcement.version.clone(),
            id: announcement.id.clone(),
            title: announcement.title.clone(),
            body: announcement.body.clone(),
            preview: announcement.preview,
        }
    });
    let release_notes =
        app.state
            .latest_release_notes
            .as_ref()
            .map(|notes| protocol::ClientShellReleaseNotes {
                version: notes.version.clone(),
                body: notes.body.clone(),
                preview: notes.preview,
            });

    let agents: Vec<protocol::ClientShellAgent> = agents;
    let agent_repositories = repositories_of(app, &agents, &panes);
    let mut shell = protocol::ClientShellSnapshot {
        resource_facts: None,
        view_binding: view_binding(app),
        popup_command_id: app.popup_command_id().map(str::to_owned),
        agent_repositories,
        boot_id: boot_id.to_owned(),
        revision,
        config_diagnostic: config_diagnostic.map(str::to_owned),
        product_announcement,
        update_available: app.state.update_available.clone(),
        update_install_command: app.state.update_install_command.clone(),
        server_keybindings_toml: app.client_shell_keybindings_profile().map(str::to_owned),
        latest_release_notes_available: app.state.latest_release_notes_available,
        integration_updates_available: app.state.integration_updates_available(),
        worktree_directory: app.state.worktree_directory.to_string_lossy().into_owned(),
        release_notes,
        focused_workspace_id,
        focused_tab_id,
        focused_pane_id,
        tab_bar_right,
        tab_bar_right_separator: app.state.tab_bar_right_separator.clone(),
        agent_view_label,
        agent_order,
        workspaces,
        tabs,
        panes,
        agents,
        commands: app.client_shell_command_manifest(),
    };
    let mut facts = resource_facts(app, &shell);
    facts.tab_bar_styles = tab_bar_styles;
    facts.tab_bar_look = tab_bar_look;
    facts.tab_bar_notification = tab_bar_notification;
    shell.resource_facts = Some(facts);
    (shell, completions)
}

pub(super) struct RenderedPaneSurface {
    pub(super) frame: FrameData,
    pub(super) panes: Vec<protocol::PaneSurfacePane>,
    pub(super) splits: Vec<protocol::PaneSurfaceSplit>,
    pub(super) popup: Option<Box<protocol::ClientShellPopupSurface>>,
    /// The popup's text as a pane has it, under its terminal id, for windows that take it.
    pub(super) popup_pane: Option<protocol::PaneSurfacePane>,
    pub(super) graphics: protocol::SurfaceGraphicsScene,
    pub(super) graphics_delivery: crate::kitty_graphics::surface::DeliveryCache,
    pub(super) graphics_sources: crate::kitty_graphics::surface::SourceFiles,
}

fn resource_facts(
    app: &app::App,
    snapshot: &protocol::ClientShellSnapshot,
) -> protocol::ClientShellResourceFacts {
    use std::collections::BTreeMap;
    let mut workspace_pins = BTreeMap::new();
    let mut workspace_heads = BTreeMap::new();
    let mut workspace_appearance = BTreeMap::new();
    for (public, state) in snapshot.workspaces.iter().zip(&app.state.workspaces) {
        if let Some(order) = state.pin_order {
            workspace_pins.insert(public.workspace_id.clone(), order);
        }
        if let Some(appearance) = state.shown_appearance() {
            workspace_appearance.insert(
                public.workspace_id.clone(),
                protocol::ClientWorkspaceAppearance {
                    glyph: appearance.glyph.clone(),
                    color: appearance.color.clone(),
                },
            );
        }
        if let Some(head) = state.cached_git_detached_head.as_ref() {
            workspace_heads.insert(
                public.workspace_id.clone(),
                protocol::ClientWorkspaceHead {
                    label: head.label(),
                    short_oid: head.short_oid.clone(),
                    operation: head.operation_name().map(str::to_owned),
                },
            );
        }
    }
    let mut pane_names = BTreeMap::new();
    let mut pane_pins = BTreeMap::new();
    let mut pane_todos = BTreeMap::new();
    let mut pane_tasks = BTreeMap::new();
    let mut background_activity = BTreeMap::new();
    let mut background_count = BTreeMap::new();
    let mut pane_process = BTreeMap::new();
    let mut pane_terminals = BTreeMap::new();
    let agent_panes: std::collections::HashMap<&str, bool> = snapshot
        .agents
        .iter()
        .map(|agent| (agent.pane_id.as_str(), agent.name.is_some()))
        .collect();
    let mut agent_identities = BTreeMap::new();
    let mut agent_changed_at = BTreeMap::new();
    for public in &snapshot.panes {
        let Some((ws_idx, pane_id)) = app.parse_pane_id(&public.pane_id) else {
            continue;
        };
        pane_names.insert(
            public.pane_id.clone(),
            app.state.pane_display_label(ws_idx, pane_id),
        );
        let Some(terminal) = app.state.pane_terminal(pane_id) else {
            continue;
        };
        pane_terminals.insert(public.pane_id.clone(), terminal.id.as_str().to_owned());
        if let Some(&has_name) = agent_panes.get(public.pane_id.as_str()) {
            agent_identities.insert(
                public.pane_id.clone(),
                protocol::ClientAgentIdentity {
                    pane_key: Some(terminal.pane_key.clone()),
                    conversation: terminal.conversation().map(|(agent, reference)| {
                        protocol::ClientAgentConversation {
                            agent: agent.to_owned(),
                            reference: reference.to_owned(),
                        }
                    }),
                    name_is_title: has_name.then(|| terminal.agent_name.is_none()),
                },
            );
            if let Some(at) = terminal.last_agent_state_change_at_ms {
                agent_changed_at.insert(public.pane_id.clone(), at);
            }
        }
        if let Some(order) = terminal.pin_order {
            pane_pins.insert(public.pane_id.clone(), order);
        }
        pane_todos.insert(
            public.pane_id.clone(),
            protocol::ClientPaneTodoSummary {
                total: terminal.todos().len(),
                open: terminal.outstanding_todo_count(),
                highest_priority: terminal
                    .highest_outstanding_todo_priority()
                    .map(|priority| match priority {
                        crate::terminal::todo::TodoPriority::High => "high".to_owned(),
                        crate::terminal::todo::TodoPriority::Normal => "normal".to_owned(),
                        crate::terminal::todo::TodoPriority::Low => "low".to_owned(),
                    }),
                revision: terminal.todo_revision(),
            },
        );
        // Only panes that have tasks, and only what was counted when the cache
        // last changed: nothing here scans the tasks.
        if let Some(counts) = app.tasks.pane_counts(&terminal.pane_key) {
            pane_tasks.insert(
                public.pane_id.clone(),
                protocol::ClientPaneTaskSummary {
                    open: counts.open as usize,
                    pending: counts.pending as usize,
                    conflicts: counts.conflicts as usize,
                    revision: counts.revision,
                },
            );
        }
        background_activity.insert(public.pane_id.clone(), terminal.background_work());
        if terminal.background_count() > 0 {
            background_count.insert(public.pane_id.clone(), terminal.background_count());
        }
        if terminal.is_suspended() {
            pane_process.insert(
                public.pane_id.clone(),
                protocol::ClientPaneProcessState::Suspended,
            );
        }
    }
    let mut tab_sync = BTreeMap::new();
    for public in &snapshot.tabs {
        let Some((ws_idx, tab_idx)) = app.parse_tab_id(&public.tab_id) else {
            continue;
        };
        let Some(tab) = app
            .state
            .workspaces
            .get(ws_idx)
            .and_then(|ws| ws.tabs.get(tab_idx))
        else {
            continue;
        };
        if tab.sync.is_some() {
            tab_sync.insert(
                public.tab_id.clone(),
                protocol::ClientTabSync {
                    members: tab
                        .synced_panes()
                        .into_iter()
                        .filter_map(|pane| app.public_pane_id(ws_idx, pane))
                        .collect(),
                    ending: tab.sync_ending(),
                },
            );
        }
    }
    protocol::ClientShellResourceFacts {
        server_version: Some(crate::build_info::version()),
        workspace_pins: Some(workspace_pins),
        pane_pins: Some(pane_pins),
        pane_names: Some(pane_names),
        workspace_heads: Some(workspace_heads),
        pane_todos: Some(pane_todos),
        pane_tasks: (!pane_tasks.is_empty()).then_some(pane_tasks),
        background_activity: Some(background_activity),
        background_count: Some(background_count),
        tab_sync: Some(tab_sync),
        notifications: Some(protocol::ClientNotificationSummary {
            total: app.state.notification_log.len(),
            unread: app.state.notification_log.unread_count(),
            unread_attention: Some(app.state.notification_log.unread_attention_count()),
            latest_id: app.state.notification_log.latest_id(),
            latest_note: client_note(app, |_| true),
            kept_note: client_note(app, app::state::NotificationEntry::is_kept),
        }),
        workspace_sort: Some(
            match app.state.workspace_sort {
                crate::app::state::WorkspaceSort::Manual => "manual",
                crate::app::state::WorkspaceSort::Priority => "priority",
            }
            .to_owned(),
        ),
        host_label: {
            static HOST_LABEL: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
            HOST_LABEL
                .get_or_init(crate::platform::short_hostname)
                .clone()
        },
        macos_services_lost: app.macos_services_lost().then_some(true),
        pane_process: (!pane_process.is_empty()).then_some(pane_process),
        pane_terminals: Some(pane_terminals),
        agent_identities: Some(agent_identities),
        agent_changed_at: Some(agent_changed_at),
        tab_bar_styles: None,
        tab_bar_look: None,
        tab_bar_notification: None,
        workspace_appearance: Some(workspace_appearance),
    }
}

#[derive(Debug)]
pub(super) enum SurfaceRenderDeferred {
    Synchronized,
    Changed,
}

pub(super) fn render_pane_surface(
    app: &mut app::App,
    target: Option<crate::ui::TabSurfaceTarget>,
    area: Rect,
    resize_panes: bool,
    show_popup: bool,
    cell_size: crate::kitty_graphics::HostCellSize,
    graphics_delivery: &crate::kitty_graphics::surface::DeliveryCache,
    client_id: u64,
) -> Result<RenderedPaneSurface, SurfaceRenderDeferred> {
    let layout = crate::ui::compute_tab_surface_for(
        &app.state,
        &app.terminal_runtimes,
        target,
        area,
        resize_panes,
        cell_size,
    );
    let mut content_revisions_before = std::collections::HashMap::new();
    if let Some(target) = target {
        for pane in &layout.pane_infos {
            if let Some(runtime) = app.state.runtime_for_pane_in_workspace(
                &app.terminal_runtimes,
                target.workspace_index,
                pane.id,
            ) {
                let (synchronized, epoch) = runtime.synchronized_output_state();
                if synchronized {
                    return Err(SurfaceRenderDeferred::Synchronized);
                }
                let revision = runtime.content_seq();
                content_revisions_before.insert(pane.id, (epoch, revision));
            }
        }
    }
    let popup_revision_before = if show_popup {
        app.state
            .popup_pane
            .as_ref()
            .and_then(|popup| app.terminal_runtimes.get(&popup.terminal_id))
            .map(|runtime| {
                let (synchronized, epoch) = runtime.synchronized_output_state();
                if synchronized {
                    return Err(SurfaceRenderDeferred::Synchronized);
                }
                Ok(epoch)
            })
            .transpose()?
    } else {
        None
    };
    let (buffer, cursor, hyperlinks, layout) =
        crate::server::render_stream::render_tab_surface_virtual(
            &app.state,
            &app.terminal_runtimes,
            layout,
            area,
        );
    let panes = target
        .map(|target| {
            let workspace_index = target.workspace_index;
            layout
                .pane_infos
                .iter()
                .filter_map(|pane| {
                    app.public_pane_id(workspace_index, pane.id).map(|pane_id| {
                        let runtime = app.state.runtime_for_pane_in_workspace(
                            &app.terminal_runtimes,
                            workspace_index,
                            pane.id,
                        );
                        let mouse_reporting =
                            runtime.is_some_and(|runtime| runtime.mouse_reporting_enabled());
                        let sgr_pixel_mouse =
                            runtime.is_some_and(|runtime| runtime.sgr_pixel_mouse_enabled());
                        let (pixel_width, pixel_height) = if cell_size.is_known() {
                            (
                                u32::from(pane.inner_rect.width) * cell_size.width_px,
                                u32::from(pane.inner_rect.height) * cell_size.height_px,
                            )
                        } else {
                            (0, 0)
                        };
                        let content_revision = runtime.map_or(0, |runtime| {
                            let after = runtime.content_seq();
                            if content_revisions_before
                                .get(&pane.id)
                                .is_some_and(|&(_, before)| before == after)
                                && after.is_multiple_of(2)
                            {
                                after
                            } else {
                                after | 1
                            }
                        });
                        protocol::PaneSurfacePane {
                            pane_id,
                            content_revision,
                            rect: pane.rect.into(),
                            inner_rect: pane.inner_rect.into(),
                            scrollbar_rect: pane.scrollbar_rect.map(Into::into),
                            scroll: runtime
                                .and_then(|runtime| runtime.scroll_metrics())
                                .map(surface_scroll_metrics),
                            focused: pane.is_focused,
                            mouse_reporting,
                            sgr_pixel_mouse,
                            alternate_screen_active: runtime
                                .is_some_and(|runtime| runtime.alternate_screen_active()),
                            pixel_width,
                            pixel_height,
                        }
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let pane_frames = layout
        .pane_infos
        .iter()
        .map(|pane| pane.rect)
        .collect::<Vec<_>>();
    let splits = layout
        .split_borders
        .iter()
        .filter_map(|split| {
            let hit_rect = split_hit_rect(
                split,
                app.state.pane_borders.draws_borders(),
                app.state.pane_gaps,
                &pane_frames,
            )?;
            let direction = match split.direction {
                ratatui::layout::Direction::Horizontal => {
                    protocol::PaneSurfaceSplitDirection::Horizontal
                }
                ratatui::layout::Direction::Vertical => {
                    protocol::PaneSurfaceSplitDirection::Vertical
                }
            };
            Some(protocol::PaneSurfaceSplit {
                direction,
                pos: split.pos,
                area: split.area.into(),
                hit_rect: hit_rect.into(),
                path: split.path.clone(),
            })
        })
        .collect();
    let (popup, popup_pane) = show_popup
        .then(|| render_popup_surface(app, area, resize_panes, cell_size))
        .flatten()
        .unzip();
    let (graphics, next_graphics_delivery, graphics_sources) =
        crate::server::client_shell_graphics::collect(
            app,
            &layout.pane_infos,
            &layout.split_borders,
            popup.as_deref(),
            target,
            cell_size,
            graphics_delivery,
            client_id,
        );
    if let Some(target) = target {
        for (&pane_id, &(epoch, _)) in &content_revisions_before {
            if let Some(runtime) = app.state.runtime_for_pane_in_workspace(
                &app.terminal_runtimes,
                target.workspace_index,
                pane_id,
            ) {
                let (synchronized, after_epoch) = runtime.synchronized_output_state();
                if synchronized {
                    return Err(SurfaceRenderDeferred::Synchronized);
                }
                if after_epoch != epoch {
                    return Err(SurfaceRenderDeferred::Changed);
                }
            }
        }
    }
    if let Some(before) = popup_revision_before {
        if let Some(runtime) = app
            .state
            .popup_pane
            .as_ref()
            .and_then(|popup| app.terminal_runtimes.get(&popup.terminal_id))
        {
            let (synchronized, after_epoch) = runtime.synchronized_output_state();
            if synchronized {
                return Err(SurfaceRenderDeferred::Synchronized);
            }
            if after_epoch != before {
                return Err(SurfaceRenderDeferred::Changed);
            }
        }
    }
    Ok(RenderedPaneSurface {
        frame: FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, cursor, &hyperlinks),
        panes,
        splits,
        popup,
        popup_pane,
        graphics,
        graphics_delivery: next_graphics_delivery,
        graphics_sources,
    })
}

fn render_popup_surface(
    app: &app::App,
    area: Rect,
    resize_runtime: bool,
    cell_size: crate::kitty_graphics::HostCellSize,
) -> Option<(
    Box<protocol::ClientShellPopupSurface>,
    protocol::PaneSurfacePane,
)> {
    let popup = app.state.popup_pane.as_ref()?;
    let geometry = if resize_runtime {
        resize_popup_runtime(app, area, cell_size)?
    } else {
        crate::popup_size::resolve_popup_geometry(popup.width, popup.height, area)?
    };
    let runtime = app.terminal_runtimes.get(&popup.terminal_id)?;
    let content_area = Rect::new(0, 0, geometry.inner.width, geometry.inner.height);
    let revision_before = runtime.content_seq();
    let (buffer, cursor) =
        crate::server::render_stream::render_terminal_virtual(runtime, content_area);
    let hyperlinks = runtime.visible_hyperlinks(content_area);
    let title = app
        .state
        .terminals
        .get(&popup.terminal_id)
        .and_then(|terminal| terminal.manual_label.clone())
        .unwrap_or_else(|| "popup".to_owned());
    let (pixel_width, pixel_height) = if cell_size.is_known() {
        (
            u32::from(content_area.width) * cell_size.width_px,
            u32::from(content_area.height) * cell_size.height_px,
        )
    } else {
        (0, 0)
    };
    let surface = protocol::ClientShellPopupSurface {
        terminal_id: popup.terminal_id.to_string(),
        title,
        width: popup.width.map(client_popup_size),
        height: popup.height.map(client_popup_size),
        frame: FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, cursor, &hyperlinks),
        mouse_reporting: runtime.mouse_reporting_enabled(),
        sgr_pixel_mouse: runtime.sgr_pixel_mouse_enabled(),
        pixel_width,
        pixel_height,
    };
    let pane = protocol::PaneSurfacePane {
        pane_id: surface.terminal_id.clone(),
        content_revision: shown_revision(revision_before, runtime.content_seq()),
        rect: content_area.into(),
        inner_rect: content_area.into(),
        scrollbar_rect: None,
        scroll: runtime.scroll_metrics().map(surface_scroll_metrics),
        focused: false,
        mouse_reporting: surface.mouse_reporting,
        sgr_pixel_mouse: surface.sgr_pixel_mouse,
        alternate_screen_active: runtime.alternate_screen_active(),
        pixel_width,
        pixel_height,
    };
    Some((Box::new(surface), pane))
}

/// The revision of cells drawn between two reads: an odd one, which no request
/// accepts, when output came in between.
fn shown_revision(before: u64, after: u64) -> u64 {
    if before == after && after.is_multiple_of(2) {
        after
    } else {
        after | 1
    }
}

fn surface_scroll_metrics(
    metrics: crate::pane::ScrollMetrics,
) -> protocol::PaneSurfaceScrollMetrics {
    protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: metrics.offset_from_bottom as u64,
        max_offset_from_bottom: metrics.max_offset_from_bottom as u64,
        viewport_rows: metrics.viewport_rows as u64,
    }
}

pub(super) fn resize_popup_runtime(
    app: &app::App,
    area: Rect,
    cell_size: crate::kitty_graphics::HostCellSize,
) -> Option<crate::popup_size::PopupResolvedGeometry> {
    let popup = app.state.popup_pane.as_ref()?;
    let geometry = crate::popup_size::resolve_popup_geometry(popup.width, popup.height, area)?;
    let runtime = app.terminal_runtimes.get(&popup.terminal_id)?;
    if !app
        .state
        .direct_attach_resize_locks
        .contains(&popup.terminal_id)
    {
        runtime.resize(
            geometry.inner.height,
            geometry.inner.width,
            cell_size.width_px,
            cell_size.height_px,
        );
    }
    Some(geometry)
}

fn client_popup_size(size: crate::popup_size::PopupSize) -> protocol::ClientShellPopupSize {
    match size {
        crate::popup_size::PopupSize::Cells(cells) => protocol::ClientShellPopupSize::Cells(cells),
        crate::popup_size::PopupSize::Percent(percent) => {
            protocol::ClientShellPopupSize::Percent(percent)
        }
    }
}

fn split_hit_rect(
    split: &crate::layout::SplitBorder,
    pane_borders: bool,
    pane_gaps: bool,
    pane_frames: &[Rect],
) -> Option<Rect> {
    let hit = match (split.direction, pane_borders, pane_gaps) {
        (ratatui::layout::Direction::Horizontal, true, false) => {
            Rect::new(split.pos, split.area.y, 1, split.area.height)
        }
        (ratatui::layout::Direction::Horizontal, true, true) => {
            let start = split.pos.saturating_sub(1);
            Rect::new(
                start,
                split.area.y,
                split.pos.saturating_sub(start).saturating_add(1),
                split.area.height,
            )
        }
        (ratatui::layout::Direction::Horizontal, false, true) => Rect::new(
            split.pos.checked_sub(1)?,
            split.area.y,
            1,
            split.area.height,
        ),
        (ratatui::layout::Direction::Vertical, true, false) => {
            Rect::new(split.area.x, split.pos, split.area.width, 1)
        }
        (ratatui::layout::Direction::Vertical, true, true) => {
            let start = split.pos.saturating_sub(1);
            Rect::new(
                split.area.x,
                start,
                split.area.width,
                split.pos.saturating_sub(start).saturating_add(1),
            )
        }
        (ratatui::layout::Direction::Vertical, false, true) => {
            Rect::new(split.area.x, split.pos.checked_sub(1)?, split.area.width, 1)
        }
        (_, false, false) => return None,
    };
    if !pane_borders
        && pane_frames.iter().any(|pane| {
            hit.x < pane.right()
                && hit.right() > pane.x
                && hit.y < pane.bottom()
                && hit.bottom() > pane.y
        })
    {
        return None;
    }
    Some(hit)
}

/// The newest note of the log that is `wanted`, as the clients draw it.
fn client_note(
    app: &app::App,
    wanted: impl Fn(&crate::app::state::NotificationEntry) -> bool,
) -> Option<protocol::ClientNote> {
    app.state
        .notification_log
        .entries_newest_first()
        .find(|entry| entry.note.is_some() && wanted(entry))
        .map(|entry| protocol::ClientNote {
            id: entry.id,
            title: entry.title.clone(),
            body: entry.context.lines().next().unwrap_or_default().to_owned(),
            level: entry
                .note
                .map(|note| note.level.name().to_owned())
                .unwrap_or_default(),
            update: entry.note.is_some_and(|note| note.update),
            pane_id: entry.target.as_ref().and_then(|target| {
                let ws_idx = app
                    .state
                    .workspaces
                    .iter()
                    .position(|workspace| workspace.id == target.workspace_id)?;
                app.public_pane_id(ws_idx, target.pane_id)
            }),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn a_server_that_lost_macos_services_tells_its_clients() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("one")];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        app.macos_services = Some(crate::platform::MacosServices {
            context: crate::platform::MacosServiceContext::Unknown,
            reachable: false,
        });

        let (shell, _) = snapshot_with_completions(&app, "boot", 1, None, None);
        let facts = shell.resource_facts.expect("optional facts");
        assert_eq!(facts.macos_services_lost, Some(true));
    }

    /// V12 (fork issue 528): the server sends each space's appearance by
    /// public workspace id, and only for spaces that have one.
    #[tokio::test(flavor = "current_thread")]
    async fn resource_facts_carry_workspace_appearance() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![
            crate::workspace::Workspace::test_new("one"),
            crate::workspace::Workspace::test_new("two"),
        ];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();

        let (shell, _) = snapshot_with_completions(&app, "boot", 1, None, None);
        assert_eq!(
            shell.resource_facts.unwrap().workspace_appearance,
            Some(std::collections::BTreeMap::new()),
            "always sent, empty when no space has one"
        );

        app.state.workspaces[1].set_appearance(Some(crate::workspace::SpaceAppearance {
            glyph: Some("\u{f489}".into()),
            color: Some("mauve".into()),
        }));
        let (shell, _) = snapshot_with_completions(&app, "boot", 2, None, None);
        assert_eq!(
            shell.resource_facts.unwrap().workspace_appearance,
            Some(std::collections::BTreeMap::from([(
                app.public_workspace_id(1),
                protocol::ClientWorkspaceAppearance {
                    glyph: Some("\u{f489}".into()),
                    color: Some("mauve".into()),
                },
            )]))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn agent_identities_name_the_panes_that_run_an_agent_and_no_other() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![
            crate::workspace::Workspace::test_new("one"),
            crate::workspace::Workspace::test_new("two"),
        ];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();

        let (shell, _) = snapshot_with_completions(&app, "boot", 1, None, None);
        assert_eq!(
            shell.resource_facts.unwrap().agent_identities,
            Some(std::collections::BTreeMap::new())
        );

        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let public = app.public_pane_id(0, pane_id).unwrap();
        let terminal_id = app.state.pane_terminal(pane_id).unwrap().id.clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_hook_authority_with_session_ref(
            "test".into(),
            "pi".into(),
            crate::detect::AgentState::Idle,
            None,
            crate::agent_resume::AgentSessionRef::id("talk-1"),
            None,
        );
        let pane_key = terminal.pane_key.clone();
        assert!(!pane_key.is_empty());

        let (shell, _) = snapshot_with_completions(&app, "boot", 2, None, None);
        assert_eq!(
            shell.resource_facts.unwrap().agent_identities,
            Some(std::collections::BTreeMap::from([(
                public,
                protocol::ClientAgentIdentity {
                    pane_key: Some(pane_key),
                    conversation: Some(protocol::ClientAgentConversation {
                        agent: "pi".into(),
                        reference: "talk-1".into(),
                    }),
                    name_is_title: None,
                },
            )]))
        );

        // Its title stands in for a name until it is given one.
        let is_title = |app: &crate::app::App| {
            let (shell, _) = snapshot_with_completions(app, "boot", 3, None, None);
            let identities = shell.resource_facts.unwrap().agent_identities.unwrap();
            let identity = identities.into_values().next().unwrap();
            (shell.agents[0].name.clone(), identity.name_is_title)
        };
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_terminal_title(Some("reviewer".into()));
        assert_eq!(is_title(&app), (Some("reviewer".into()), Some(true)));
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.agent_name = Some("reviewer".into());
        assert_eq!(is_title(&app), (Some("reviewer".into()), Some(false)));
    }

    /// Fork issue 633. The time belongs to `state_change_seq`, so it never makes
    /// a snapshot differ by itself.
    #[tokio::test(flavor = "current_thread")]
    async fn the_time_of_the_last_change_goes_with_its_number() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![
            crate::workspace::Workspace::test_new("one"),
            crate::workspace::Workspace::test_new("two"),
        ];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let public = app.public_pane_id(0, pane_id).unwrap();
        let report = |app: &mut crate::app::App, state| {
            app.state
                .handle_app_event(crate::events::AppEvent::StateChanged {
                    pane_id,
                    agent: Some(crate::detect::Agent::Pi),
                    state,
                    visible_blocker: false,
                    visible_working: true,
                    background_work: false,
                    blocked_reason: None,
                    process_exited: false,
                    observed_at: std::time::Instant::now(),
                });
        };
        report(&mut app, crate::detect::AgentState::Working);
        let (first, _) = snapshot_with_completions(&app, "boot", 1, None, None);
        let times = first.resource_facts.as_ref().unwrap();
        let times = times.agent_changed_at.as_ref().unwrap();
        assert_eq!(
            times.keys().collect::<Vec<_>>(),
            [&public],
            "no plain shell"
        );
        assert!(times[&public] > 1_790_000_000_000, "unix ms: {times:?}");
        assert_eq!(first.agents[0].state_change_seq, 1);

        std::thread::sleep(std::time::Duration::from_millis(5));
        report(&mut app, crate::detect::AgentState::Working);
        let (second, _) = snapshot_with_completions(&app, "boot", 1, None, None);
        assert_eq!(second, first);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_suspended_pane_is_named_to_clients_and_a_running_one_is_not() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("one")];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();

        let (shell, _) = snapshot_with_completions(&app, "boot", 1, None, None);
        assert_eq!(shell.resource_facts.unwrap().pane_process, None);

        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        assert!(app.state.suspend_pane(
            pane_id,
            std::time::Instant::now(),
            crate::terminal::state::Suspension::new(crate::platform::SuspendCause::PaneJobEnded)
        ));
        let (shell, _) = snapshot_with_completions(&app, "boot", 2, None, None);
        let public = app.public_pane_id(0, pane_id).unwrap();
        assert_eq!(
            shell.resource_facts.unwrap().pane_process,
            Some(std::collections::BTreeMap::from([(
                public,
                protocol::ClientPaneProcessState::Suspended
            )]))
        );
    }

    // Fork issue 337: a client delivers input it held for a pane only to the same terminal.
    #[tokio::test(flavor = "current_thread")]
    async fn each_pane_names_its_terminal_to_clients() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("one")];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();

        let (shell, _) = snapshot_with_completions(&app, "boot", 1, None, None);
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let public = app.public_pane_id(0, pane_id).unwrap();
        let terminal = app
            .state
            .pane_terminal(pane_id)
            .unwrap()
            .id
            .as_str()
            .to_owned();
        assert_eq!(
            shell.resource_facts.unwrap().pane_terminals,
            Some(std::collections::BTreeMap::from([(public, terminal)]))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pane_tasks_fact_counts_the_tasks_bound_to_each_pane_and_leaves_the_rest_out() {
        use crate::tasks::{
            HostId, Origin, PaneBinding, Rev, StoreEvent, StoreKey, Task, TaskId, Timestamp, Via,
            WatchEvent,
        };
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let mut workspace = crate::workspace::Workspace::test_new("one");
        workspace.test_add_tab(None);
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        let mut keys: Vec<String> = app
            .state
            .terminals
            .values()
            .map(|terminal| terminal.pane_key.clone())
            .collect();
        keys.sort();
        let bound_key = keys[0].clone();

        let mut put = |id: &str, closed: bool| {
            let mut task = Task::new(
                HostId::local(),
                TaskId::new(id).unwrap(),
                "a task",
                Origin {
                    host: "local".into(),
                    by: "x".into(),
                    via: Via::Cli,
                },
                Timestamp("2026-10-21T20:00:00Z".into()),
            )
            .unwrap();
            task.pane = Some(PaneBinding {
                host: "local".into(),
                session: "default".into(),
                pane_key: Some(bound_key.clone()),
                label: "p".into(),
            });
            if closed {
                task.status = crate::tasks::TaskStatus::Done;
            }
            app.tasks.apply(StoreEvent::Changed(WatchEvent {
                key: StoreKey::from(&task.key()),
                rev: Rev(1),
                value: Some(serde_json::to_vec(&task).unwrap()),
                at: None,
            }));
        };
        put("tk-open-1", false);
        put("tk-open-2", false);
        put("tk-done", true);

        let (shell, _) = snapshot_with_completions(&app, "boot", 1, None, None);
        let facts = shell.resource_facts.expect("optional facts");
        let tasks = facts.pane_tasks.expect("one pane has tasks");
        assert_eq!(tasks.len(), 1, "only the pane that has tasks is listed");
        let pane = shell
            .panes
            .iter()
            .find(|pane| {
                let (_, id) = app.parse_pane_id(&pane.pane_id).unwrap();
                app.state.pane_terminal(id).unwrap().pane_key == bound_key
            })
            .unwrap();
        let counts = &tasks[&pane.pane_id];
        assert_eq!((counts.open, counts.pending, counts.conflicts), (2, 0, 0));
        assert!(counts.revision > 0);

        // A server with no tasks sends no such fact at all.
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut quiet = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        quiet.state.workspaces = vec![crate::workspace::Workspace::test_new("one")];
        quiet.state.active = Some(0);
        quiet.state.ensure_test_terminals();
        let (shell, _) = snapshot_with_completions(&quiet, "boot", 1, None, None);
        assert!(shell.resource_facts.unwrap().pane_tasks.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn snapshot_metadata_skips_scroll_reads_and_preserves_public_session_data() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let mut workspace = crate::workspace::Workspace::test_new("active");
        workspace.test_add_tab(None);
        app.state.workspaces = vec![workspace, crate::workspace::Workspace::test_new("hidden")];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        let history = (0..40)
            .map(|line| format!("line-{line}\r\n"))
            .collect::<String>();
        for (index, terminal) in app.state.terminals.values_mut().enumerate() {
            if index < 2 {
                terminal.set_detected_state(
                    Some(crate::detect::Agent::Pi),
                    crate::detect::AgentState::Working,
                );
                terminal.agent_name = Some(format!("agent-{index}"));
                terminal.last_agent_state_change_seq = Some(5);
                terminal.last_agent_completion_seq = Some(7);
            }
            let runtime = crate::terminal::TerminalRuntime::test_with_scrollback_bytes(
                20,
                5,
                1000,
                history.as_bytes(),
            );
            runtime.scroll_up(3);
            app.terminal_runtimes.insert(terminal.id.clone(), runtime);
        }

        let metadata = app.session_metadata_snapshot();
        assert_eq!(metadata.panes.len(), 3);
        assert_eq!(metadata.agents.len(), 2);
        assert!(metadata.panes.iter().all(|pane| pane.scroll.is_none()));
        assert!(app
            .terminal_runtimes
            .values()
            .all(|runtime| runtime.test_scroll_metrics_reads() == 0));

        let mut public = app.session_snapshot();
        for pane in &mut public.panes {
            let scroll = pane
                .scroll
                .take()
                .expect("public session must expose scroll");
            assert_eq!(scroll.offset_from_bottom, 3);
            assert!(scroll.max_offset_from_bottom >= 3);
            assert_eq!(scroll.viewport_rows, 5);
        }
        assert_eq!(metadata, public);
        assert!(app
            .terminal_runtimes
            .values()
            .all(|runtime| runtime.test_scroll_metrics_reads() == 1));

        let (shell, completions) = snapshot_with_completions(&app, "boot", 9, None, None);
        assert_eq!(shell.panes.len(), 3);
        assert_eq!(shell.agents.len(), 2);
        let facts = shell
            .resource_facts
            .as_ref()
            .expect("supported optional facts");
        assert_eq!(
            facts.macos_services_lost, None,
            "a healthy server says nothing"
        );
        assert!(facts.workspace_pins.as_ref().unwrap().is_empty());
        assert!(facts.pane_pins.as_ref().unwrap().is_empty());
        for pane in &shell.panes {
            let todos = &facts.pane_todos.as_ref().unwrap()[&pane.pane_id];
            assert_eq!((todos.total, todos.open), (0, 0));
            assert!(!facts.background_activity.as_ref().unwrap()[&pane.pane_id]);
        }
        assert!(facts.tab_sync.as_ref().unwrap().is_empty());
        assert_eq!(shell.focused_pane_id, metadata.focused_pane_id);
        for (pane, public_pane) in shell.panes.iter().zip(&metadata.panes) {
            assert_eq!(pane.pane_id, public_pane.pane_id);
            assert_eq!(pane.workspace_id, public_pane.workspace_id);
            assert_eq!(pane.tab_id, public_pane.tab_id);
            assert_eq!(pane.cwd, public_pane.cwd);
        }
        for (agent, public_agent) in shell.agents.iter().zip(&metadata.agents) {
            assert_eq!(agent.pane_id, public_agent.pane_id);
            assert_eq!(agent.name, public_agent.name);
            assert_eq!(agent.agent_status, public_agent.agent_status);
            assert_eq!(agent.state_change_seq, 5);
        }
        assert_eq!(completions.revision, 9);
        assert_eq!(completions.completions.len(), 2);
        assert!(completions.completions.iter().all(|(_, seq)| *seq == 7));
        assert!(app
            .terminal_runtimes
            .values()
            .all(|runtime| runtime.test_scroll_metrics_reads() == 1));
    }

    /// Fork issue 664: every redraw of every window read the screen of every Claude pane.
    #[tokio::test(flavor = "current_thread")]
    async fn the_snapshot_of_a_window_reads_no_screen_and_the_api_still_has_the_sessions() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = ["claude", "codex"]
            .map(crate::workspace::Workspace::test_new)
            .into();
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        let agents = [crate::detect::Agent::Claude, crate::detect::Agent::Codex];
        for (workspace, agent) in app.state.workspaces.iter().zip(agents) {
            let root = workspace.tabs[0].root_pane;
            let id = workspace.terminal_id(root).unwrap().clone();
            let terminal = app.state.terminals.get_mut(&id).unwrap();
            terminal.set_detected_state(Some(agent), crate::detect::AgentState::Idle);
            if agent == crate::detect::Agent::Codex {
                terminal.set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
                    source: "herdr:codex".into(),
                    agent: "codex".into(),
                    session_ref: crate::agent_resume::AgentSessionRef::id("t1").unwrap(),
                });
            }
            let runtime =
                crate::terminal::TerminalRuntime::test_with_scrollback_bytes(20, 5, 0, b"ready");
            app.terminal_runtimes.insert(id, runtime);
        }
        let reads = |app: &crate::app::App| -> usize {
            let runtimes = app.terminal_runtimes.values();
            runtimes.map(|it| it.test_detection_text_reads()).sum()
        };

        let (shell, _) = snapshot_with_completions(&app, "boot", 1, None, None);
        assert_eq!((shell.panes.len(), shell.agents.len()), (2, 2));
        assert_eq!(reads(&app), 0);

        // What the API answers has the session of each pane and of each agent, as before.
        let public = app.session_snapshot();
        let of_panes = public.panes.iter().map(|pane| &pane.agent_session);
        let of_agents = public.agents.iter().map(|agent| &agent.agent_session);
        for sessions in [of_panes.collect::<Vec<_>>(), of_agents.collect()] {
            let ids = sessions.iter().map(|session| {
                let session = session.as_ref()?;
                assert!(session.restore_argv.is_some());
                Some(session.value.as_str())
            });
            assert_eq!(ids.collect::<Vec<_>>(), [None, Some("t1")]);
        }
        assert!(reads(&app) > 0, "the count is of these screens");

        // The rest is the same.
        let mut window = app.session_metadata_snapshot();
        for (pane, public) in window.panes.iter_mut().zip(&public.panes) {
            assert!(pane.agent_session.is_none() && pane.scroll.is_none());
            pane.agent_session = public.agent_session.clone();
            pane.scroll = public.scroll;
        }
        for (agent, public) in window.agents.iter_mut().zip(&public.agents) {
            assert!(agent.agent_session.is_none());
            agent.agent_session = public.agent_session.clone();
        }
        assert_eq!(window, public);
    }

    #[test]
    fn snapshot_projects_cached_release_and_update_facts() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.integration_recommendations.clear();
        app.state.update_available = Some("0.8.3".into());
        app.state.update_install_command = "herdr update".into();
        app.state.latest_release_notes_available = true;
        app.state.latest_release_notes = Some(crate::release_notes::ReleaseNotes {
            version: "0.8.3".into(),
            body: "### Changed\n- Client shell".into(),
            preview: true,
        });

        let snapshot = snapshot(&app, "boot", 7, None, None);

        assert_eq!(snapshot.update_available.as_deref(), Some("0.8.3"));
        assert_eq!(snapshot.update_install_command, "herdr update");
        assert!(snapshot.latest_release_notes_available);
        assert!(!snapshot.integration_updates_available);
        assert_eq!(
            snapshot.release_notes.as_ref().map(|notes| (
                notes.version.as_str(),
                notes.body.as_str(),
                notes.preview
            )),
            Some(("0.8.3", "### Changed\n- Client shell", true))
        );
    }

    #[test]
    fn snapshot_counts_unread_entries_that_need_the_person_apart() {
        use crate::app::state::{ToastKind, ToastNotification};
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let mut post = |kind| {
            app.state.notification_log.post(
                &ToastNotification {
                    kind,
                    title: "note".into(),
                    context: "space · 1".into(),
                    position: None,
                    target: None,
                    anchor_pane: None,
                },
                1,
            )
        };
        let read = post(ToastKind::NeedsAttention);
        post(ToastKind::NeedsAttention);
        post(ToastKind::Finished);
        post(ToastKind::UpdateInstalled);
        app.state.notification_log.mark_read(read);
        let counts = |app: &crate::app::App| {
            snapshot(app, "boot", 1, None, None)
                .resource_facts
                .and_then(|facts| facts.notifications)
                .map(|summary| (summary.unread, summary.unread_attention))
        };
        assert_eq!(counts(&app), Some((3, Some(1))));
        app.state.notification_log.mark_all_seen();
        assert_eq!(counts(&app), Some((0, Some(0))), "none is not unknown");
    }

    #[test]
    fn styled_status_entries_reach_the_snapshot_with_icon_in_text_and_colours_as_a_fact() {
        use crate::app::state::{TabBarSegmentStyle, TabBarStatusSegment};
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.tab_bar_right = vec![
            TabBarStatusSegment::Text(Some("prod".into())),
            TabBarStatusSegment::Text(Some("plain".into())),
            TabBarStatusSegment::Text(None),
        ];
        app.state.tab_bar_right_styles = vec![
            TabBarSegmentStyle {
                icon: Some("*".into()),
                fg: None,
                bg: Some("#336699".into()),
                italic: true,
                value_fg: Some("#abcdef".into()),
                kind: "text",
            },
            TabBarSegmentStyle::default(),
            TabBarSegmentStyle {
                icon: None,
                fg: None,
                bg: Some("#ff0000".into()),
                italic: false,
                value_fg: None,
                kind: "text",
            },
        ];

        let snapshot = snapshot(&app, "boot", 1, None, None);
        let texts: Vec<_> = snapshot
            .tab_bar_right
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(
            texts,
            ["*  prod", "plain"],
            "icon is part of the text, two spaces after it"
        );
        let styles = snapshot
            .resource_facts
            .as_ref()
            .and_then(|facts| facts.tab_bar_styles.clone())
            .expect("styles fact");
        assert_eq!(
            styles.len(),
            2,
            "one per shown segment, hidden ones skipped"
        );
        assert_eq!(styles[0].bg.as_deref(), Some("#336699"));
        assert!(styles[0].italic, "italic travels with the style");
        assert_eq!(styles[0].kind.as_deref(), Some("text"));
        assert_eq!(styles[1], protocol::ClientTabBarStyle::default());

        // No colour anywhere: no fact.
        app.state.tab_bar_right_styles = vec![TabBarSegmentStyle::default(); 3];
        let plain = super::snapshot(&app, "boot", 2, None, None);
        assert!(plain
            .resource_facts
            .as_ref()
            .is_some_and(|facts| facts.tab_bar_styles.is_none()));
    }

    #[test]
    fn notification_entry_sends_its_slot_as_a_fact_and_no_segment() {
        use crate::app::state::{TabBarSegmentStyle, TabBarStatusSegment};
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.tab_bar_right = vec![
            TabBarStatusSegment::Text(Some("a".into())),
            TabBarStatusSegment::Notification,
            TabBarStatusSegment::Text(None),
            TabBarStatusSegment::Text(Some("b".into())),
        ];
        app.state.tab_bar_right_styles = vec![
            TabBarSegmentStyle::default(),
            TabBarSegmentStyle {
                bg: Some("#336699".into()),
                ..Default::default()
            },
            TabBarSegmentStyle::default(),
            TabBarSegmentStyle::default(),
        ];
        let snapshot = snapshot(&app, "boot", 1, None, None);
        let texts: Vec<_> = snapshot
            .tab_bar_right
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(texts, ["a", "b"], "the entry is not a segment");
        let slot = snapshot
            .resource_facts
            .as_ref()
            .and_then(|facts| facts.tab_bar_notification.clone())
            .expect("slot fact");
        assert_eq!(slot.position, 1, "after the one segment shown before it");
        assert_eq!(slot.style.bg.as_deref(), Some("#336699"));

        app.state.tab_bar_right = vec![TabBarStatusSegment::Text(Some("a".into()))];
        app.state.tab_bar_right_styles = vec![TabBarSegmentStyle::default()];
        let none = super::snapshot(&app, "boot", 2, None, None);
        assert!(none
            .resource_facts
            .as_ref()
            .is_some_and(|facts| facts.tab_bar_notification.is_none()));
    }

    #[test]
    fn chip_look_sends_the_icon_and_value_colour_apart_and_the_look_alone() {
        use crate::app::state::{TabBarSegmentStyle, TabBarStatusSegment};
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.tab_bar_right = vec![TabBarStatusSegment::Text(Some("host-a".into()))];
        app.state.tab_bar_right_styles = vec![TabBarSegmentStyle {
            icon: Some("H".into()),
            bg: Some("#d78700".into()),
            value_fg: Some("#abcdef".into()),
            ..Default::default()
        }];
        // The pill look sends neither the icon nor the look.
        let pill = snapshot(&app, "boot", 1, None, None);
        let facts = pill.resource_facts.as_ref().expect("facts");
        assert!(facts.tab_bar_look.is_none());
        let styles = facts.tab_bar_styles.as_ref().expect("styles");
        assert!(styles[0].icon.is_none() && styles[0].value_fg.is_none());
        assert_eq!(pill.tab_bar_right[0].text, "H  host-a");

        app.state.tab_bar_chip = Some(crate::app::state::TabBarChipLook {
            value_bg: "#31353f".into(),
            value_fg: "#abb2bf".into(),
        });
        let chip = snapshot(&app, "boot", 2, None, None);
        let facts = chip.resource_facts.as_ref().expect("facts");
        let look = facts.tab_bar_look.as_ref().expect("look");
        assert_eq!(look.look, "chip");
        assert_eq!(look.value_bg.as_deref(), Some("#31353f"));
        let styles = facts.tab_bar_styles.as_ref().expect("styles");
        assert_eq!(styles[0].icon.as_deref(), Some("H"));
        assert_eq!(styles[0].value_fg.as_deref(), Some("#abcdef"));
        assert_eq!(
            chip.tab_bar_right[0].text, "H  host-a",
            "the folded text stays for old clients"
        );
    }

    #[test]
    fn snapshot_badges_only_outdated_integrations() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.integration_recommendations =
            vec![crate::integration::IntegrationRecommendation {
                target: crate::api::schema::IntegrationTarget::Claude,
                label: "claude",
                command: "claude",
                available: true,
                path: std::path::PathBuf::from("claude-hook"),
                state: crate::integration::IntegrationStatusKind::NotInstalled,
            }];

        assert!(!snapshot(&app, "boot", 1, None, None).integration_updates_available);

        app.state.integration_recommendations[0].state =
            crate::integration::IntegrationStatusKind::Outdated;
        assert!(snapshot(&app, "boot", 2, None, None).integration_updates_available);
    }

    #[test]
    fn split_hits_follow_released_border_and_gap_geometry() {
        let horizontal = crate::layout::SplitBorder {
            pos: 20,
            direction: ratatui::layout::Direction::Horizontal,
            ratio: 0.5,
            area: Rect::new(2, 3, 40, 12),
            path: vec![false],
        };
        assert_eq!(
            split_hit_rect(&horizontal, true, false, &[]),
            Some(Rect::new(20, 3, 1, 12))
        );
        assert_eq!(
            split_hit_rect(&horizontal, true, true, &[]),
            Some(Rect::new(19, 3, 2, 12))
        );
        assert_eq!(
            split_hit_rect(&horizontal, false, true, &[]),
            Some(Rect::new(19, 3, 1, 12))
        );
        assert_eq!(split_hit_rect(&horizontal, false, false, &[]), None);

        let vertical = crate::layout::SplitBorder {
            pos: 9,
            direction: ratatui::layout::Direction::Vertical,
            ratio: 0.5,
            area: Rect::new(2, 3, 40, 12),
            path: vec![true],
        };
        assert_eq!(
            split_hit_rect(&vertical, true, true, &[]),
            Some(Rect::new(2, 8, 40, 2))
        );

        let edge = crate::layout::SplitBorder {
            pos: 0,
            direction: ratatui::layout::Direction::Horizontal,
            ratio: 0.5,
            area: Rect::new(0, 0, 1, 4),
            path: Vec::new(),
        };
        assert_eq!(
            split_hit_rect(&edge, true, true, &[]),
            Some(Rect::new(0, 0, 1, 4))
        );
        assert_eq!(split_hit_rect(&edge, false, true, &[]), None);
        assert_eq!(
            split_hit_rect(&horizontal, false, true, &[Rect::new(19, 3, 1, 12)]),
            None
        );
    }
}
