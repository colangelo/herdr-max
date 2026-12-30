use super::*;

pub(super) fn merged_config_diagnostic(
    local: Option<&str>,
    endpoint: Option<&str>,
) -> Option<String> {
    match (local, endpoint) {
        (Some(local), Some(endpoint)) if local == endpoint => {
            Some(format!("client + endpoint: {local}"))
        }
        (Some(local), Some(endpoint)) => Some(format!("client: {local}\nendpoint: {endpoint}")),
        (Some(local), None) => Some(local.to_owned()),
        (None, Some(endpoint)) => Some(endpoint.to_owned()),
        (None, None) => None,
    }
}

/// Shown while the endpoint's server cannot reach macOS services, as after a
/// logout took its login session (fork issue 228).
pub(super) const MACOS_SERVICES_LOST_NOTICE: &str = "server lost its macOS session: DNS, keychain and launchctl fail in its panes; run `herdr server restart` from Terminal.app";

/// The endpoint's warning line: a server that lost its macOS session, then its
/// config diagnostic.
pub(super) fn endpoint_diagnostic(
    snapshot: &crate::protocol::ClientShellSnapshot,
) -> Option<String> {
    let lost = snapshot
        .resource_facts
        .as_ref()
        .and_then(|facts| facts.macos_services_lost)
        .unwrap_or(false);
    match (lost, snapshot.config_diagnostic.as_deref()) {
        (true, Some(config)) => Some(format!(
            "{}\n{config}",
            crate::build_info::named(MACOS_SERVICES_LOST_NOTICE)
        )),
        (true, None) => Some(crate::build_info::named(MACOS_SERVICES_LOST_NOTICE).into_owned()),
        (false, config) => config.map(str::to_owned),
    }
}

impl ClientShellState {
    pub(super) fn refresh_host_palette(&mut self) -> bool {
        let effective = crate::app::client_palette_for_appearance(
            &self.config.theme_runtime,
            self.host_appearance,
            &self.host_theme,
        );
        let preview = if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            settings
                .original_theme_name
                .clone_from(&self.config.theme_runtime.manual_name);
            settings.original_palette = effective.clone();
            settings.theme_preview.as_deref()
        } else {
            None
        };
        let palette = if let Some(name) = preview {
            self.config.theme_name = name.to_owned();
            crate::app::client_palette_for_theme(&self.config.theme_runtime, name, &self.host_theme)
        } else {
            effective
        };
        if self.config.palette == palette {
            return false;
        }
        self.config.palette = palette;
        true
    }

    pub(super) fn set_local_config_diagnostic(&mut self, diagnostic: Option<String>) {
        self.local_config_diagnostic = diagnostic;
        let endpoint = self.snapshot.as_deref().and_then(endpoint_diagnostic);
        self.config_diagnostic =
            merged_config_diagnostic(self.local_config_diagnostic.as_deref(), endpoint.as_deref());
    }

    pub(super) fn persist_chrome_preferences(&mut self, outcome: &mut ClientShellInput) {
        let Some(path) = self.config.preferences_path.as_deref() else {
            return;
        };
        let mut collapsed_groups = self.collapsed_groups.iter().cloned().collect::<Vec<_>>();
        collapsed_groups.sort();
        let mut remote_collapsed_groups = self
            .remote_collapsed_groups
            .iter()
            .filter_map(|(endpoint_id, groups)| {
                let ClientEndpointId::Ssh(profile_id) = endpoint_id else {
                    return None;
                };
                let mut collapsed_groups = groups.iter().cloned().collect::<Vec<_>>();
                collapsed_groups.sort();
                (!collapsed_groups.is_empty()).then(|| preferences::ClientRemoteCollapsedGroups {
                    profile_id: profile_id.to_string(),
                    collapsed_groups,
                })
            })
            .collect::<Vec<_>>();
        remote_collapsed_groups.sort_by(|left, right| left.profile_id.cmp(&right.profile_id));
        // Another window of this computer writes this file too.
        let stored = preferences::load(path)
            .map(|stored| (stored.superspace_looks, stored.superspace_hidden_machines));
        let superspaces = self.config.superspaces.save_over(stored);
        let preferences = preferences::ClientChromePreferences {
            sidebar_width: self.sidebar_width_manual.then_some(self.sidebar_width),
            sidebar_section_split: self
                .sidebar_section_split_manual
                .then_some(self.sidebar_section_split),
            sidebar_collapsed: self
                .sidebar_collapsed_manual
                .then_some(self.sidebar_collapsed),
            agent_panel_sort: self
                .agent_panel_sort_manual
                .then_some(self.config.agent_panel_sort),
            idle_agents_open: self.config.idle_agents_open,
            superspace: superspaces.chosen,
            superspaces_folded: superspaces.folded,
            superspace_looks: superspaces.looks,
            superspace_hidden_machines: superspaces.hidden_machines,
            collapsed_groups,
            remote_collapsed_groups,
        };
        if let Err(error) = preferences::store(path, preferences) {
            self.set_endpoint_error(error);
            outcome.repaint = true;
        }
    }

    pub(crate) fn reload_client_config(&mut self) {
        match crate::config::load_live_config() {
            Ok(loaded) => {
                let agent_panel_sort = self.config.agent_panel_sort;
                let mut diagnostics = self.config.apply_live_config(
                    &loaded.config,
                    &loaded.diagnostics,
                    &loaded.invalid_sections,
                );
                diagnostics.extend(self.config.superspaces.reload_groups());
                self.refresh_host_palette();
                if !self.sidebar_width_manual {
                    self.sidebar_width = self.config.sidebar_width;
                }
                if self.agent_panel_sort_manual {
                    self.config.agent_panel_sort = agent_panel_sort;
                }
                self.set_local_config_diagnostic(self.config.local_config_diagnostic(&diagnostics));
                if let Some(snapshot) = self.snapshot.as_deref() {
                    let profile = snapshot.server_keybindings_toml.clone();
                    let commands = snapshot.commands.clone();
                    if let Err(err) = self
                        .config
                        .apply_snapshot_keybindings(profile.as_deref(), &commands)
                    {
                        self.set_endpoint_error(err);
                    }
                }
            }
            Err(diagnostics) => {
                self.set_local_config_diagnostic(self.config.local_config_diagnostic(&diagnostics));
            }
        }
        self.refresh_superspaces();
        self.refresh_ghosts(std::time::Instant::now());
        self.reconcile_input_source();
    }
}

impl ClientShellConfig {
    pub(crate) fn from_config(config: &Config) -> Self {
        let theme_runtime = crate::app::client_theme_runtime_from_config(config);
        Self {
            show_host: config.ui.show_host,
            notification_center_position: config.ui.notification_center_position,
            show_pane_todos: config.ui.show_pane_todo_indicator,
            todo_color: config
                .ui
                .pane_todo_color
                .as_deref()
                .map(crate::config::parse_color),
            display_panes_duration: std::time::Duration::from_millis(
                crate::config::clamp_display_panes_ms(config.ui.display_panes_ms),
            ),
            repeat_time: std::time::Duration::from_millis(crate::config::clamp_repeat_time_ms(
                config.ui.repeat_time_ms,
            )),
            follow_workspace: true,
            follow_agent: true,
            host_background: None,
            sidebar_overflow: config.ui.sidebar_overflow,
            bar_style: config.ui.bar_style,
            tab_bar_style: config.ui.tab_bar_style,
            sidebar_search: config.ui.sidebar_search,
            sidebar_fog: config.sidebar_fog().0,
            sidebar_fog_tint: config.sidebar_fog().1,
            sidebar_fade: config.sidebar_fade(),
            sidebar_fog_style: config.sidebar_fog_style(),

            sidebar_style: config.ui.sidebar_style,
            sidebar_active_border: config.ui.sidebar_active_border,
            sidebar_border_style: config.ui.pane_border_active_style,
            sidebar_border_color: config
                .ui
                .pane_border_active_color
                .as_deref()
                .map(crate::config::parse_color),
            show_workspace_numbers: config.ui.show_workspace_numbers,
            show_agent_numbers: config.ui.show_agent_numbers,
            workspace_number_color: config
                .ui
                .workspace_number_color
                .as_deref()
                .map(crate::config::parse_color),
            agent_number_color: config
                .ui
                .agent_number_color
                .as_deref()
                .map(crate::config::parse_color),
            workspace_number_prefix: config.ui.workspace_number_prefix.clone(),
            agent_number_prefix: config.ui.agent_number_prefix.clone(),

            sidebar_width: config.ui.sidebar_width,
            sidebar_min_width: config.ui.sidebar_min_width,
            sidebar_max_width: config.ui.sidebar_max_width,
            sidebar_start_collapsed: config.ui.sidebar_start_collapsed,
            sidebar_collapsed_mode: config.ui.sidebar_collapsed_mode,
            mobile_width_threshold: config.ui.mobile_width_threshold,
            tab_bar_position: config.ui.tab_bar_position,
            hide_tab_bar_when_single_tab: config.ui.hide_tab_bar_when_single_tab,
            spaces: config.ui.sidebar.spaces.clone(),
            agents: config.ui.sidebar.agents.clone(),
            agent_panel_sort: config.ui.agent_panel_sort,
            agent_panel_order: config.ui.agent_panel_status_order(),
            agent_panel_fold_idle: config.ui.agent_panel_fold_idle,
            idle_agents_open: false,
            stopped_agents_open: false,
            spaces_grouping: config.ui.spaces_grouping,
            ghosts: config.ui.ghosts,
            superspaces: super::superspaces::Superspaces::from_config(config),
            workspace_sort: config.ui.workspace_sort,
            state_presentation: super::state_presentation::StatePresentation::from_config(config),
            status_spinner: config.ui.status_spinner,
            status_spinner_interval: std::time::Duration::from_millis(
                config.ui.status_spinner_ms.clamp(
                    crate::config::MIN_STATUS_SPINNER_MS,
                    crate::config::MAX_STATUS_SPINNER_MS,
                ),
            ),
            spinner_frame: 0,
            sort_motion: super::list_order::SortMotion::from_config(config),
            workspace_order: config.ui.workspace_status_order(),
            status_indicators: config.ui.status_indicators,
            sound_enabled: config.ui.sound.enabled,
            show_agent_labels_on_pane_borders: config.ui.show_agent_labels_on_pane_borders,
            toast_delivery: config.ui.toast.delivery,
            toast_delay_seconds: config.ui.toast.delay_seconds,
            herdr_toast: config.ui.toast.herdr,
            toast_position: config.ui.toast.herdr.position,
            copy_on_select: config.ui.copy_on_select,
            clipboard_toast_enabled: config.ui.toast.clipboard.enabled,
            clipboard_toast_position: config.ui.toast.clipboard.position,
            theme_name: theme_runtime.manual_name.clone(),
            theme_runtime,
            palette: crate::app::client_palette_from_config(config),
            keybinds: config
                .live_keybinds_with_diagnostics()
                .map(|(keybinds, _diagnostics)| keybinds)
                .unwrap_or_else(|_diagnostics| LiveKeybindConfig {
                    prefix: config.prefix_keys(),
                    keybinds: config.keybinds(),
                }),
            local_keys: config.keys.clone(),
            keybinding_source: ClientShellKeybindingSource::Local,
            prompt_new_tab_name: config.ui.prompt_new_tab_name,
            prompt_new_workspace_name: config.ui.prompt_new_workspace_name,
            confirm_close: config.ui.confirm_close,
            palette_send_default_mode: config.palette.send.default_mode,
            palette_send_busy: config.palette.send.busy,
            mouse_capture: config.ui.mouse_capture,
            mouse_scroll_lines: config.ui.mouse_scroll_lines(),
            smooth_scroll: config.ui.smooth_scroll,
            right_click_passthrough_modifiers: config.ui.right_click_passthrough_modifiers(),
            redraw_on_focus_gained: config.ui.redraw_on_focus_gained,
            switch_ascii_input_source_in_prefix: config
                .experimental
                .switch_ascii_input_source_in_prefix,
            local_config_path: crate::config::config_path(),
            preferences_path: None,
            preferences: preferences::ClientChromePreferences::default(),
            startup_config_diagnostic: None,
            startup_onboarding: false,
        }
    }

    pub(crate) fn with_startup_config_diagnostic(mut self, diagnostic: Option<String>) -> Self {
        self.startup_config_diagnostic = diagnostic;
        self
    }

    pub(crate) fn with_startup_onboarding(mut self, show: bool) -> Self {
        self.startup_onboarding = show;
        self
    }

    pub(crate) fn with_keybinding_source(mut self, source: ClientShellKeybindingSource) -> Self {
        self.keybinding_source = source;
        self.keybinds.keybinds.custom_commands.clear();
        self
    }

    pub(crate) fn uses_endpoint_keybindings(&self) -> bool {
        self.keybinding_source == ClientShellKeybindingSource::Endpoint
    }

    pub(super) fn local_config_diagnostic(&self, diagnostics: &[String]) -> Option<String> {
        if self.uses_endpoint_keybindings() {
            crate::config::config_diagnostic_summary_without_keybindings(diagnostics)
        } else {
            crate::config::config_diagnostic_summary(diagnostics)
        }
    }

    /// Takes the groups that a person made in the window, and returns what is wrong
    /// with their file.
    pub(crate) fn load_superspace_groups(&mut self, path: std::path::PathBuf) -> Vec<String> {
        self.superspaces.load_groups(path)
    }

    pub(crate) fn with_local_endpoint(self, socket_path: &std::path::Path) -> Self {
        self.with_preferences_path(preferences::path_for_local_endpoint(socket_path))
    }

    pub(crate) fn with_process_endpoint_preferences(self, socket_path: &std::path::Path) -> Self {
        self.with_endpoint_preferences(
            socket_path,
            std::env::var(crate::remote::REMOTE_PREFERENCES_ENV_VAR)
                .ok()
                .as_deref(),
        )
    }

    pub(crate) fn with_endpoint_preferences(
        self,
        socket_path: &std::path::Path,
        remote_identity: Option<&str>,
    ) -> Self {
        let identity = remote_identity
            .and_then(|value| serde_json::from_str::<(String, String)>(value).ok())
            .filter(|(target, session)| !target.is_empty() && !session.is_empty());
        match identity {
            Some((target, session)) => {
                self.with_preferences_path(preferences::path_for_remote_endpoint(&target, &session))
            }
            None => self.with_local_endpoint(socket_path),
        }
    }

    pub(super) fn with_preferences_path(mut self, path: std::path::PathBuf) -> Self {
        self.preferences = preferences::load(&path).unwrap_or_default();
        self.preferences_path = Some(path);
        self
    }

    pub(super) fn apply_snapshot_keybindings(
        &mut self,
        profile: Option<&str>,
        commands: &[crate::protocol::ClientShellCommand],
    ) -> Result<(), String> {
        let mut keybinds = match self.keybinding_source {
            ClientShellKeybindingSource::Endpoint => crate::config::keybindings_from_profile_toml(
                profile.ok_or("endpoint did not publish its keybindings")?,
            )?,
            ClientShellKeybindingSource::RemoteLocal => return Ok(()),
            ClientShellKeybindingSource::Local => {
                let mut config = crate::config::Config {
                    keys: self.local_keys.clone(),
                    ..Default::default()
                };
                config.keys.command = commands
                    .iter()
                    .filter_map(|command| {
                        let action_type = match command.action {
                            crate::protocol::ClientShellCommandAction::Shell => {
                                crate::config::CommandKeybindType::Shell
                            }
                            crate::protocol::ClientShellCommandAction::Pane => {
                                crate::config::CommandKeybindType::Pane
                            }
                            crate::protocol::ClientShellCommandAction::Popup => {
                                crate::config::CommandKeybindType::Popup
                            }
                            crate::protocol::ClientShellCommandAction::PluginAction => {
                                crate::config::CommandKeybindType::PluginAction
                            }
                            crate::protocol::ClientShellCommandAction::Unknown => return None,
                        };
                        Some(crate::config::CommandKeybindConfig {
                            key: if command.binding_labels.len() == 1 {
                                crate::config::BindingConfig::One(command.binding_labels[0].clone())
                            } else {
                                crate::config::BindingConfig::Many(command.binding_labels.clone())
                            },
                            // The client never executes this field; preserve the opaque endpoint ID
                            // through the shared config collision resolver.
                            command: command.command_id.clone(),
                            action_type,
                            description: command.description.clone(),
                            width: None,
                            height: None,
                            spare: false,
                        })
                    })
                    .collect();
                config
                    .live_keybinds_with_diagnostics()
                    .map(|(keybinds, _diagnostics)| keybinds)
                    .map_err(|diagnostics| diagnostics.join("; "))?
            }
        };
        if self.keybinding_source == ClientShellKeybindingSource::Endpoint {
            for command in commands {
                let Ok(action) = command.action.try_into() else {
                    continue;
                };
                keybinds
                    .keybinds
                    .custom_commands
                    .push(crate::config::CustomCommandKeybind {
                        bindings: crate::config::ActionKeybinds::from_labels(
                            &command.binding_labels,
                        )?,
                        label: command.binding_label.clone(),
                        command: command.command_id.clone(),
                        action,
                        description: command.description.clone(),
                        width: None,
                        height: None,
                        spare: false,
                    });
            }
        }
        self.keybinds = keybinds;
        Ok(())
    }

    pub(super) fn apply_live_config(
        &mut self,
        config: &Config,
        load_diagnostics: &[String],
        invalid_sections: &[String],
    ) -> Vec<String> {
        let mut diagnostics = load_diagnostics.to_vec();
        let invalid_section =
            |section: &str| invalid_sections.iter().any(|invalid| invalid == section);

        if !invalid_section("keys")
            && self.keybinding_source != ClientShellKeybindingSource::Endpoint
        {
            match config.live_keybinds_with_diagnostics() {
                Ok((mut keybinds, keybind_diagnostics)) => {
                    self.local_keys = config.keys.clone();
                    if self.keybinding_source == ClientShellKeybindingSource::RemoteLocal {
                        keybinds.keybinds.custom_commands.clear();
                    }
                    self.keybinds = keybinds;
                    diagnostics.extend(keybind_diagnostics);
                }
                Err(keybind_diagnostics) => diagnostics.extend(
                    keybind_diagnostics
                        .into_iter()
                        .map(|diagnostic| format!("{diagnostic}; kept current keybinds")),
                ),
            }
        }

        if !invalid_section("palette") {
            self.palette_send_default_mode = config.palette.send.default_mode;
            self.palette_send_busy = config.palette.send.busy;
        }

        self.superspaces
            .apply_live_config(config, !invalid_section("ui"));
        diagnostics.extend(config.superspaces.diagnostics());

        if !invalid_section("ui") {
            if let Some(diagnostic) = config.invalid_sidebar_bounds_diagnostic() {
                diagnostics.push(format!("{diagnostic}; keeping previous [ui] settings"));
            } else {
                let ui = &config.ui;
                self.display_panes_duration = std::time::Duration::from_millis(
                    crate::config::clamp_display_panes_ms(ui.display_panes_ms),
                );
                self.repeat_time = std::time::Duration::from_millis(
                    crate::config::clamp_repeat_time_ms(ui.repeat_time_ms),
                );
                self.show_host = ui.show_host;
                self.notification_center_position = ui.notification_center_position;
                self.show_pane_todos = ui.show_pane_todo_indicator;
                self.todo_color = ui
                    .pane_todo_color
                    .as_deref()
                    .map(crate::config::parse_color);
                self.sidebar_overflow = config.ui.sidebar_overflow;
                self.bar_style = config.ui.bar_style;
                self.tab_bar_style = config.ui.tab_bar_style;
                self.sidebar_search = config.ui.sidebar_search;
                self.sidebar_fog = config.sidebar_fog().0;
                self.sidebar_fog_tint = config.sidebar_fog().1;
                self.sidebar_fade = config.sidebar_fade();
                self.sidebar_fog_style = config.sidebar_fog_style();

                self.sidebar_style = config.ui.sidebar_style;
                self.sidebar_active_border = config.ui.sidebar_active_border;
                self.sidebar_border_style = config.ui.pane_border_active_style;
                self.sidebar_border_color = config
                    .ui
                    .pane_border_active_color
                    .as_deref()
                    .map(crate::config::parse_color);
                self.show_workspace_numbers = config.ui.show_workspace_numbers;
                self.show_agent_numbers = config.ui.show_agent_numbers;
                self.workspace_number_color = config
                    .ui
                    .workspace_number_color
                    .as_deref()
                    .map(crate::config::parse_color);
                self.agent_number_color = config
                    .ui
                    .agent_number_color
                    .as_deref()
                    .map(crate::config::parse_color);
                self.workspace_number_prefix = config.ui.workspace_number_prefix.clone();
                self.agent_number_prefix = config.ui.agent_number_prefix.clone();

                diagnostics.extend(ui.sound.diagnostics());
                self.sidebar_width = ui.sidebar_width;
                self.sidebar_min_width = ui.sidebar_min_width;
                self.sidebar_max_width = ui.sidebar_max_width;
                self.sidebar_collapsed_mode = ui.sidebar_collapsed_mode;
                self.mobile_width_threshold = ui.mobile_width_threshold;
                self.tab_bar_position = ui.tab_bar_position;
                self.hide_tab_bar_when_single_tab = ui.hide_tab_bar_when_single_tab;
                self.spaces = ui.sidebar.spaces.clone();
                self.agents = ui.sidebar.agents.clone();
                self.agent_panel_sort = ui.agent_panel_sort;
                self.agent_panel_order = ui.agent_panel_status_order();
                self.agent_panel_fold_idle = ui.agent_panel_fold_idle;
                self.spaces_grouping = ui.spaces_grouping;
                self.ghosts = ui.ghosts;
                self.workspace_sort = ui.workspace_sort;
                diagnostics.extend(ui.status_order_diagnostics());
                self.state_presentation =
                    super::state_presentation::StatePresentation::from_config(config);
                self.status_spinner = ui.status_spinner;
                self.status_spinner_interval =
                    std::time::Duration::from_millis(ui.status_spinner_ms.clamp(
                        crate::config::MIN_STATUS_SPINNER_MS,
                        crate::config::MAX_STATUS_SPINNER_MS,
                    ));
                self.sort_motion.apply_live_config(config);
                self.workspace_order = ui.workspace_status_order();
                self.status_indicators = ui.status_indicators;
                self.sound_enabled = ui.sound.enabled;
                self.show_agent_labels_on_pane_borders = ui.show_agent_labels_on_pane_borders;
                self.toast_delivery = ui.toast.delivery;
                self.toast_delay_seconds = ui.toast.delay_seconds;
                self.herdr_toast = ui.toast.herdr;
                self.toast_position = ui.toast.herdr.position;
                self.copy_on_select = ui.copy_on_select;
                self.clipboard_toast_enabled = ui.toast.clipboard.enabled;
                self.clipboard_toast_position = ui.toast.clipboard.position;
                self.prompt_new_tab_name = ui.prompt_new_tab_name;
                self.prompt_new_workspace_name = ui.prompt_new_workspace_name;
                self.confirm_close = ui.confirm_close;
                self.mouse_capture = ui.mouse_capture;
                self.mouse_scroll_lines = ui.mouse_scroll_lines();
                self.smooth_scroll = ui.smooth_scroll;
                self.right_click_passthrough_modifiers = ui.right_click_passthrough_modifiers();
                self.redraw_on_focus_gained = ui.redraw_on_focus_gained;
            }
        }

        if !invalid_section("theme") {
            self.theme_runtime = crate::app::client_theme_runtime_from_config(config);
            self.theme_name = self.theme_runtime.manual_name.clone();
            self.palette = crate::app::client_palette_from_config(config);
        }
        if !invalid_section("experimental") {
            self.switch_ascii_input_source_in_prefix =
                config.experimental.switch_ascii_input_source_in_prefix;
        }

        diagnostics
    }

    pub(super) fn layout(
        &self,
        cols: u16,
        rows: u16,
        sidebar_collapsed: bool,
        tab_count: usize,
        sidebar_width: u16,
    ) -> ClientShellLayout {
        if cols <= self.mobile_width_threshold {
            let header_height = rows.min(2);
            return ClientShellLayout {
                sidebar: Rect::default(),
                tab_bar: Rect::default(),
                mobile_header: Rect::new(0, 0, cols, header_height),
                pane_surface: Rect::new(0, header_height, cols, rows.saturating_sub(header_height)),
            };
        }

        let sidebar_width = if sidebar_collapsed {
            match self.sidebar_collapsed_mode {
                SidebarCollapsedModeConfig::Compact => {
                    4 + u16::from(matches!(
                        self.sidebar_active_border,
                        crate::config::SidebarActiveBorderConfig::Left
                            | crate::config::SidebarActiveBorderConfig::Right
                    ))
                }
                SidebarCollapsedModeConfig::Hidden => 0,
            }
        } else {
            let (min, max) = crate::config::validated_sidebar_bounds(
                self.sidebar_min_width,
                self.sidebar_max_width,
            )
            .unwrap_or((18, 36));
            sidebar_width.clamp(min, max)
        }
        .min(cols.saturating_sub(1));
        let main = Rect::new(sidebar_width, 0, cols.saturating_sub(sidebar_width), rows);
        let show_tab_bar = rows > 1 && !(self.hide_tab_bar_when_single_tab && tab_count == 1);
        let tab_height = u16::from(show_tab_bar);
        let (tab_bar, pane_surface) = match self.tab_bar_position {
            TabBarPositionConfig::Top => (
                Rect::new(main.x, 0, main.width, tab_height),
                Rect::new(
                    main.x,
                    tab_height,
                    main.width,
                    rows.saturating_sub(tab_height),
                ),
            ),
            TabBarPositionConfig::Bottom => (
                Rect::new(
                    main.x,
                    rows.saturating_sub(tab_height),
                    main.width,
                    tab_height,
                ),
                Rect::new(main.x, 0, main.width, rows.saturating_sub(tab_height)),
            ),
        };

        ClientShellLayout {
            sidebar: Rect::new(0, 0, sidebar_width, rows),
            tab_bar,
            mobile_header: Rect::default(),
            pane_surface,
        }
    }

    pub(crate) fn initial_surface_size(&self, cols: u16, rows: u16) -> ClientSurfaceSize {
        let sidebar_collapsed = self
            .preferences
            .sidebar_collapsed
            .unwrap_or(self.sidebar_start_collapsed);
        let (min_width, max_width) =
            crate::config::validated_sidebar_bounds(self.sidebar_min_width, self.sidebar_max_width)
                .unwrap_or((18, 36));
        let sidebar_width = self
            .preferences
            .sidebar_width
            .unwrap_or(self.sidebar_width)
            .clamp(min_width, max_width);
        let surface = self
            .layout(cols, rows, sidebar_collapsed, 0, sidebar_width)
            .pane_surface;
        ClientSurfaceSize {
            cols: surface.width.max(1),
            rows: surface.height.max(1),
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    #[test]
    fn live_reload_applies_client_owned_sections() {
        let mut shell = ClientShellConfig::from_config(&Config::default());
        let mut next = Config::default();
        next.ui.sidebar_width = 31;
        next.ui.tab_bar_position = TabBarPositionConfig::Bottom;
        next.ui.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
        next.ui.status_indicators = crate::config::StatusIndicatorStyle::Symbols;
        next.ui.show_agent_labels_on_pane_borders = true;
        next.ui.sidebar_search = true;
        next.ui.sidebar.agents = toml::from_str("rows = [[{ token = 'machine', rules = [{ equals = 'Local', bold = true }] }]]\nrow_gap = 2").unwrap();
        next.keys.prefix = crate::config::BindingConfig::one("ctrl+a");

        let diagnostics = shell.apply_live_config(&next, &[], &[]);

        assert!(diagnostics.is_empty());
        assert_eq!(shell.sidebar_width, 31);
        assert!(shell.sidebar_search);
        assert_eq!(shell.tab_bar_position, TabBarPositionConfig::Bottom);
        assert_eq!(
            shell.agent_panel_sort,
            crate::config::AgentPanelSortConfig::Priority
        );
        assert_eq!(
            shell.status_indicators,
            crate::config::StatusIndicatorStyle::Symbols
        );
        assert_eq!(shell.agents.row_gap, 2);
        assert!(shell.show_agent_labels_on_pane_borders);
        assert_eq!(
            shell.agents.rows[0][0]
                .style_for_value("Local")
                .unwrap()
                .bold,
            Some(true)
        );
        let previous = shell.agents.clone();
        shell.apply_live_config(
            &Config::default(),
            &[],
            &["ui".to_owned(), "keys".to_owned()],
        );
        assert_eq!(shell.agents, previous);
        assert!(shell.show_agent_labels_on_pane_borders);
        assert_eq!(
            shell.keybinds.prefix,
            vec![(KeyCode::Char('a'), KeyModifiers::CONTROL)]
        );
        shell.apply_live_config(&Config::default(), &[], &[]);
        assert!(!shell.show_agent_labels_on_pane_borders);
    }

    #[test]
    fn repeat_time_above_the_bound_is_held_to_ten_seconds() {
        let mut config = Config::default();
        config.ui.repeat_time_ms = 999_999;
        let shell = ClientShellConfig::from_config(&config);
        assert_eq!(shell.repeat_time, std::time::Duration::from_secs(10));

        let mut live = ClientShellConfig::from_config(&Config::default());
        live.apply_live_config(&config, &[], &[]);
        assert_eq!(live.repeat_time, std::time::Duration::from_secs(10));
    }

    #[test]
    fn live_reload_turns_the_repeat_window_on_and_off() {
        let mut shell = ClientShellConfig::from_config(&Config::default());
        assert!(shell.repeat_time.is_zero());
        let mut on = Config::default();
        on.ui.repeat_time_ms = 400;
        shell.apply_live_config(&on, &[], &[]);
        assert_eq!(shell.repeat_time, std::time::Duration::from_millis(400));
        // An invalid [ui] section keeps the window as it was.
        shell.apply_live_config(&Config::default(), &[], &["ui".to_owned()]);
        assert_eq!(shell.repeat_time, std::time::Duration::from_millis(400));
        shell.apply_live_config(&Config::default(), &[], &[]);
        assert!(shell.repeat_time.is_zero());
    }

    #[test]
    fn initial_surface_size_uses_persisted_endpoint_chrome() {
        let path = std::env::temp_dir().join(format!(
            "herdr-initial-shell-preferences-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        preferences::store(
            &path,
            preferences::ClientChromePreferences {
                sidebar_width: Some(31),
                sidebar_collapsed: Some(true),
                ..preferences::ClientChromePreferences::default()
            },
        )
        .expect("persist endpoint chrome");
        let config =
            ClientShellConfig::from_config(&Config::default()).with_preferences_path(path.clone());
        let initial = config.initial_surface_size(100, 30);
        let state = ClientShellState::new(config);
        assert_eq!(initial, state.surface_size(100, 30));
        std::fs::remove_file(path).expect("remove endpoint chrome");
    }

    #[test]
    fn live_reload_preserves_invalid_client_owned_sections() {
        let mut initial = Config::default();
        initial.ui.sidebar_width = 29;
        initial.keys.prefix = crate::config::BindingConfig::one("ctrl+x");
        let mut shell = ClientShellConfig::from_config(&initial);

        let mut invalid = Config::default();
        invalid.ui.sidebar_width = 35;
        invalid.keys.prefix = crate::config::BindingConfig::one("ctrl+a");
        let invalid_sections = vec!["ui".to_owned(), "keys".to_owned()];
        shell.apply_live_config(&invalid, &[], &invalid_sections);

        assert_eq!(shell.sidebar_width, 29);
        assert_eq!(
            shell.keybinds.prefix,
            vec![(KeyCode::Char('x'), KeyModifiers::CONTROL)]
        );
    }
}
