use super::*;

pub(super) const MIN_TAB_WIDTH: u16 = 8;
pub(super) const NEW_TAB_WIDTH: u16 = 3;
pub(super) const WORKSPACE_HEADER_ROWS: u16 = 2;
const ENDPOINT_ERROR_TIMEOUT_SECS: u64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientShellKeybindingSource {
    Local,
    RemoteLocal,
    Endpoint,
}

pub(crate) struct ClientShellConfig {
    pub(super) show_host: bool,
    pub(super) notification_center_position: crate::config::NotificationCenterPositionConfig,
    pub(super) display_panes_duration: std::time::Duration,
    /// `ui.repeat_time_ms`: how long a prefix pane move keeps its keys live. Zero is off.
    pub(super) repeat_time: std::time::Duration,
    pub(super) show_pane_todos: bool,
    /// `ui.pane_todo_color`: one colour for every open todo's mark instead of
    /// the priority colours.
    pub(super) todo_color: Option<ratatui::style::Color>,
    pub(super) follow_workspace: bool,
    pub(super) follow_agent: bool,
    pub(super) host_background: Option<crate::terminal_theme::RgbColor>,
    pub(super) sidebar_overflow: crate::config::SidebarOverflowConfig,
    pub(super) bar_style: crate::config::BarStyleConfig,
    pub(super) tab_bar_style: crate::config::TabBarStyleConfig,
    /// `ui.sidebar_search`: the field is there when it is not in use too.
    pub(super) sidebar_search: bool,
    pub(super) sidebar_fog: [u32; crate::config::SIDEBAR_FOG_ROWS],
    pub(super) sidebar_fog_tint: u32,
    pub(super) sidebar_fade: [u32; crate::config::SIDEBAR_FOG_ROWS],
    pub(super) sidebar_fog_style: crate::config::SidebarFogStyle,

    pub(super) sidebar_style: crate::config::SidebarStyleConfig,
    pub(super) sidebar_active_border: crate::config::SidebarActiveBorderConfig,
    pub(super) sidebar_border_style: crate::config::PaneBorderActiveStyleConfig,
    pub(super) sidebar_border_color: Option<ratatui::style::Color>,
    pub(super) show_workspace_numbers: bool,
    pub(super) show_agent_numbers: bool,
    pub(super) workspace_number_color: Option<ratatui::style::Color>,
    pub(super) agent_number_color: Option<ratatui::style::Color>,
    pub(super) workspace_number_prefix: String,
    pub(super) agent_number_prefix: String,

    pub(super) sidebar_width: u16,
    pub(super) sidebar_min_width: u16,
    pub(super) sidebar_max_width: u16,
    pub(super) sidebar_start_collapsed: bool,
    pub(super) sidebar_collapsed_mode: SidebarCollapsedModeConfig,
    pub(super) mobile_width_threshold: u16,
    pub(super) tab_bar_position: TabBarPositionConfig,
    pub(super) hide_tab_bar_when_single_tab: bool,
    pub(super) spaces: SpacesSidebarConfig,
    pub(super) agents: crate::config::AgentsSidebarConfig,
    pub(super) agent_panel_sort: crate::config::AgentPanelSortConfig,
    pub(super) agent_panel_order: crate::config::StatusOrder,
    /// `ui.agent_panel_fold_idle`.
    pub(super) agent_panel_fold_idle: bool,
    /// The user opened the line of idle agents. Not a setting: it is saved with the
    /// client's chrome preferences.
    pub(super) idle_agents_open: bool,
    /// The user opened the line of the agents that stopped.
    pub(super) stopped_agents_open: bool,
    /// `ui.spaces_grouping`: one group per machine or one merged list (fork issue 420).
    pub(super) spaces_grouping: crate::config::SpacesGroupingConfig,
    /// `ui.ghosts`.
    pub(super) ghosts: crate::config::GhostsConfig,
    /// `ui.superspaces`, with the choice of this window.
    pub(super) superspaces: super::superspaces::Superspaces,
    /// `ui.workspace_sort`, which the merged spaces list sorts under.
    pub(super) workspace_sort: crate::config::WorkspaceSortConfig,
    pub(super) state_presentation: super::state_presentation::StatePresentation,
    pub(super) status_spinner: crate::config::StatusSpinnerConfig,
    pub(super) status_spinner_interval: std::time::Duration,
    pub(super) spinner_frame: u8,
    /// Bubble motion of the priority-sorted sidebar lists, advanced only by
    /// `tick_sort_motion`.
    pub(super) sort_motion: super::list_order::SortMotion,
    /// `ui.workspace_order`, the slots of a spaces list that sorts by state.
    pub(super) workspace_order: crate::config::StatusOrder,
    pub(super) status_indicators: crate::config::StatusIndicatorStyle,
    pub(super) sound_enabled: bool,
    pub(super) show_agent_labels_on_pane_borders: bool,
    pub(super) toast_delivery: crate::config::ToastDelivery,
    pub(super) toast_delay_seconds: u64,
    pub(super) herdr_toast: crate::config::HerdrToastConfig,
    pub(super) toast_position: crate::config::ToastHerdrPosition,
    pub(super) copy_on_select: bool,
    pub(super) clipboard_toast_enabled: bool,
    pub(super) clipboard_toast_position: crate::config::ToastClipboardPosition,
    pub(super) theme_name: String,
    pub(super) theme_runtime: crate::app::state::ThemeRuntimeConfig,
    pub(super) palette: Palette,
    pub(super) keybinds: LiveKeybindConfig,
    pub(super) local_keys: crate::config::KeysConfig,
    pub(super) keybinding_source: ClientShellKeybindingSource,
    pub(super) prompt_new_tab_name: bool,
    pub(super) prompt_new_workspace_name: bool,
    pub(super) confirm_close: bool,
    pub(super) palette_send_default_mode: crate::config::PaletteSendMode,
    pub(super) palette_send_busy: crate::config::PaletteBusyPolicy,
    pub(super) mouse_capture: bool,
    pub(super) mouse_scroll_lines: usize,
    pub(super) smooth_scroll: bool,
    pub(super) right_click_passthrough_modifiers: Option<crossterm::event::KeyModifiers>,
    pub(super) redraw_on_focus_gained: bool,
    pub(super) switch_ascii_input_source_in_prefix: bool,
    pub(super) local_config_path: std::path::PathBuf,
    pub(super) preferences_path: Option<std::path::PathBuf>,
    pub(super) preferences: preferences::ClientChromePreferences,
    pub(super) startup_config_diagnostic: Option<String>,
    pub(super) startup_onboarding: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ClientShellLayout {
    pub sidebar: Rect,
    pub tab_bar: Rect,
    pub mobile_header: Rect,
    pub pane_surface: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ClientMobileTarget {
    Machine(ClientEndpointId),
    NewWorkspace,
    Workspace {
        endpoint_id: ClientEndpointId,
        workspace_id: String,
    },
    NewTab,
    Tab {
        endpoint_id: ClientEndpointId,
        tab_id: String,
    },
    Agent {
        endpoint_id: ClientEndpointId,
        pane_id: String,
    },
    Menu(usize),
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct ShellHitMap {
    pub(super) pin_markers: Vec<(Rect, ClientEndpointId, crate::api::schema::Method)>,
    /// The note over the picture of a machine that is away.
    pub(super) pane_note: Rect,
    /// The floating notification indicator, when chrome draws one; the
    /// bottom-right notification center opens above it.
    pub(super) notification_indicator: Rect,
    /// The `notification` chip in the tab bar, when it is drawn (fork issue 509).
    pub(super) notification_chip: Rect,
    /// The entry in the log of the note that chip shows.
    pub(super) note: Option<u64>,
    pub(super) todo_board: Rect,
    /// The tab bar's work count, which opens the work panel.
    pub(super) work_count: Rect,
    pub(super) pane_todos: Vec<(Rect, String)>,
    /// The zoom button in each pane's top border.
    pub(super) pane_zooms: Vec<(Rect, String)>,
    pub(super) overflow_edges: Vec<(Rect, bool, bool, usize)>,
    pub(super) machines: Vec<MachineHit>,
    pub(super) workspaces: Vec<WorkspaceHit>,
    /// A drawn space row shows the turning icon, so the shared tick must run.
    pub(super) space_icon_turns: bool,
    pub(super) workspace_body: Rect,
    pub(super) workspace_scrollbar: Rect,
    pub(super) workspace_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) workspace_max_scroll: usize,
    pub(super) tabs: Vec<(Rect, String)>,
    pub(super) panes: Vec<PaneHit>,
    pub(super) popup: Option<PaneHit>,
    pub(super) pane_splits: Vec<PaneSplitHit>,
    pub(super) agents: Vec<(Rect, String)>,
    pub(super) endpoint_agents: Vec<(Rect, ClientEndpointId, String)>,
    pub(super) agent_body: Rect,
    pub(super) agent_scrollbar: Rect,
    pub(super) agent_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) agent_max_scroll: usize,
    pub(super) agent_sort_toggle: Rect,
    /// The `AGENTS (n)` label: held down, it shows the pane labels.
    pub(super) agent_header: Rect,
    /// The line that folds the idle agents, when it is drawn.
    pub(super) idle_agents: Rect,
    /// The line of the agents that stopped.
    pub(super) stopped_agents: Rect,
    pub(super) sidebar_divider: Rect,
    /// The row of the search field on top of the sidebar, when it is drawn.
    pub(super) sidebar_search: Rect,
    pub(super) superspaces: super::superspaces::HeaderHits,
    pub(super) sidebar_section_divider: Rect,
    pub(super) sidebar_toggle: Rect,
    pub(super) new_workspace: Rect,
    pub(super) new_tab: Rect,
    pub(super) tab_scroll_left: Rect,
    pub(super) tab_scroll_right: Rect,
    /// The status entries at the end of the tab bar.
    pub(super) status_entries: Rect,
    pub(super) mobile_switch: Rect,
    pub(super) mobile_close: Rect,
    pub(super) mobile_targets: Vec<(Rect, ClientMobileTarget)>,
    pub(super) mobile_max_scroll: usize,
    pub(super) global_launcher: Rect,
    pub(super) notification_toast: Rect,
    pub(super) global_menu_rows: Vec<(Rect, usize)>,
    pub(super) context_menu_rows: Vec<(Rect, usize)>,
    pub(super) notification_center: Option<super::notification_center::NotificationCenterLayout>,
    pub(super) todo_panel: Option<super::todo_panel::TodoPanelLayout>,
    pub(super) todo_edit: Option<super::todo_edit::TodoEditLayout>,
    pub(super) move_picker: Option<super::move_picker::MovePickerLayout>,
    pub(super) superspace_picker: super::superspaces::picker::PickerHits,
    pub(super) add_machine: super::add_machine::AddMachineHits,
    pub(super) group_form: super::superspaces::group::GroupFormHits,
    pub(super) palette: Option<super::palette::PaletteLayout>,
    pub(super) todo_board_layout: Option<super::todo_board::TodoBoardLayout>,
    pub(super) work_panel: Option<super::work_panel::WorkPanelLayout>,
    pub(super) overlay_primary: Rect,
    pub(super) overlay_clear: Rect,
    pub(super) overlay_cancel: Rect,
    pub(super) appearance_save: Rect,
    pub(super) appearance_popup: Rect,
    pub(super) appearance_swatches: Vec<(Rect, usize)>,
    pub(super) appearance_glyphs: Vec<(Rect, usize)>,
    pub(super) appearance_grid: super::space_appearance::AppearanceGridView,
    pub(super) navigator_popup: Rect,
    pub(super) navigator_search: Rect,
    pub(super) navigator_rows: Vec<(Rect, ClientNavigatorTarget)>,
    pub(super) navigator_scrollbar: Rect,
    pub(super) navigator_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) worktree_search: Rect,
    pub(super) worktree_rows: Vec<(Rect, usize)>,
    pub(super) help_popup: Rect,
    pub(super) help_scrollbar: Rect,
    pub(super) help_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) help_max_scroll: usize,
    pub(super) settings_popup: Rect,
    pub(super) settings_tabs: Vec<(Rect, ClientSettingsSection)>,
    pub(super) settings_choices: Vec<(Rect, usize)>,
    pub(super) product_announcement_scrollbar: Rect,
    pub(super) product_announcement_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) product_announcement_max_scroll: usize,
    pub(super) release_notes_scrollbar: Rect,
    pub(super) release_notes_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) release_notes_max_scroll: usize,
}

#[derive(Clone, PartialEq)]
pub(super) struct PaneHit {
    pub(super) rect: Rect,
    pub(super) inner_rect: Rect,
    pub(super) scrollbar_rect: Option<Rect>,
    pub(super) scroll: Option<crate::pane::ScrollMetrics>,
    pub(super) pane_id: String,
    pub(super) popup: bool,
    pub(super) mouse_reporting: bool,
    pub(super) sgr_pixel_mouse: bool,
    pub(super) pixel_width: u32,
    pub(super) pixel_height: u32,
}

#[derive(Clone, PartialEq)]
pub(super) struct PaneSplitHit {
    pub(super) direction: crate::protocol::PaneSurfaceSplitDirection,
    pub(super) pos: u16,
    pub(super) area: Rect,
    pub(super) hit_rect: Rect,
    pub(super) path: Vec<bool>,
    pub(super) topology_signature: u64,
}

pub(super) struct ClientPaneMouseGesture {
    pub(super) hit: PaneHit,
    pub(super) button: crossterm::event::MouseButton,
    pub(super) stripped_modifiers: crossterm::event::KeyModifiers,
    pub(super) last_event: crossterm::event::MouseEvent,
    pub(super) last_position: crate::protocol::ClientMousePosition,
}

pub(super) struct ClientWorkspacePress {
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) workspace_id: String,
    pub(super) start_column: u16,
    pub(super) start_row: u16,
}

pub(super) struct ClientTabPress {
    pub(super) tab_id: String,
    pub(super) workspace_id: String,
    pub(super) start_column: u16,
    pub(super) start_row: u16,
}

pub(super) enum ClientChromeDrag {
    SidebarWidth,
    SidebarSection,
    /// The left button is held on the `AGENTS` label: the pane labels show
    /// until it is released, with no linger.
    PaneLabelPeek,
    WorkspaceScrollbar {
        grab_row_offset: u16,
    },
    AgentScrollbar {
        grab_row_offset: u16,
    },
    HelpScrollbar {
        grab_row_offset: u16,
    },
    NavigatorScrollbar {
        grab_row_offset: u16,
    },
    AppearanceScrollbar {
        grab_row_offset: u16,
    },
    ProductAnnouncementScrollbar {
        grab_row_offset: u16,
    },
    ReleaseNotesScrollbar {
        grab_row_offset: u16,
    },
    Tab {
        tab_id: String,
        workspace_id: String,
        insert_index: Option<usize>,
    },
    Workspace {
        source_workspace_id: String,
        target: Option<(Option<String>, u16)>,
    },
    PaneSplit {
        hit: PaneSplitHit,
        tab_id: String,
        grab_offset: i32,
        last_sent_ratio: Option<f32>,
        last_sent_at: Option<std::time::Instant>,
    },
    PaneScrollbar {
        hit: PaneHit,
        grab_row_offset: u16,
        /// The pointer's row and the pane's offset at the drag's first pixel
        /// report; `None` while the host reports only cells.
        pixel_anchor: Option<(f32, usize)>,
        last_sent_offset: Option<usize>,
        last_sent_at: Option<std::time::Instant>,
    },
}

#[derive(Clone, PartialEq)]
pub(super) struct WorkspaceHit {
    pub(super) rect: Rect,
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) workspace_id: String,
    pub(super) indented: bool,
    pub(super) group_toggle: Option<(Rect, String)>,
}

#[derive(Debug)]
pub(crate) enum ClientShellAction {
    CancelQueuedEndpoint {
        endpoint_id: ClientEndpointId,
        request_id: String,
    },
    Endpoint {
        endpoint_id: ClientEndpointId,
        boot_id: String,
        request: Box<crate::api::schema::Request>,
        /// To a view that checks it: what the window showed when the person
        /// acted (fork issue 317 M2, M3).
        view: Option<crate::protocol::endpoint::EndpointViewAction>,
    },
    ClipboardWrite(Vec<u8>),
    OpenSafeWebUrl(String),
    ActivateEndpoint {
        endpoint_id: ClientEndpointId,
        target: Option<ClientEndpointFocusTarget>,
    },
    ReplayMouse(Vec<crossterm::event::MouseEvent>),
    Keybind(crate::input::KeybindAction),
}

#[derive(Default)]
pub(crate) struct ClientShellInput {
    pub detach: bool,
    pub repaint: bool,
    pub resize: bool,
    pub query_host_appearance: bool,
    pub query_host_theme: bool,
    pub requests: Vec<ClientMessage>,
    pub actions: Vec<ClientShellAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientShellMode {
    Terminal,
    Prefix,
    Navigate,
    Resize,
    Copy,
    Scroll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientShellOverlayKind {
    Onboarding,
    ProductAnnouncement,
    ReleaseNotes,
    Rename,
    ConfirmClose,
    Help,
    Navigator,
    WorktreeCreate,
    WorktreeOpen,
    WorktreeRemove,
    ContextMenu,
    GlobalMenu,
    Settings,
    NotificationCenter,
    TodoPanel,
    TodoEdit,
    TodoBoard,
    MovePicker,
    Palette,
    WorkPanel,
    SpaceAppearance,
    SidebarSearch,
    SuperspacePicker,
    AddMachine,
    Group,
}

#[derive(Debug)]
pub(super) enum ClientRenameTarget {
    /// The name of something on a machine that is not on screen.
    Elsewhere {
        endpoint_id: ClientEndpointId,
        target: Box<ClientRenameTarget>,
    },
    NewWorkspace {
        source_workspace_id: Option<String>,
        cwd: Option<String>,
        suggested_name: String,
    },
    Workspace {
        workspace_id: String,
    },
    NewTab {
        workspace_id: String,
        default_name: String,
    },
    Tab {
        tab_id: String,
        auto_name: bool,
        original_name: String,
    },
    Pane {
        pane_id: String,
    },
}

#[derive(Debug)]
pub(super) struct ClientRenameOverlay {
    pub(super) title: &'static str,
    pub(super) input: TextEditor,
    pub(super) target: ClientRenameTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientNavigatorFilter {
    Blocked,
    Working,
    Idle,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClientNavigatorTarget {
    Machine {
        endpoint_id: ClientEndpointId,
    },
    Workspace {
        endpoint_id: ClientEndpointId,
        workspace_id: String,
    },
    Pane {
        endpoint_id: ClientEndpointId,
        pane_id: String,
    },
    /// The link picker's "no link" row.
    ClearLink,
}

/// What the navigator is open for: going to a pane, or choosing the pane a
/// todo links to (fork bc502abd).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ClientNavigatorPurpose {
    #[default]
    Goto,
    TodoLink,
}

#[derive(Clone, Debug)]
pub(super) struct ClientNavigatorRow {
    pub(super) depth: u8,
    pub(super) label: String,
    pub(super) meta: String,
    pub(super) detail: String,
    pub(super) status: Option<crate::api::schema::AgentStatus>,
    /// A pane row's status column: "{agent} · {state}" or "shell".
    pub(super) status_text: String,
    pub(super) stale: bool,
    pub(super) current: bool,
    /// A space's icon, when some space in the list has one.
    pub(super) icon: Option<(String, crate::ui::SpaceIconColor)>,
    /// The pane runs an agent.
    pub(super) agent: bool,
    /// How well the row itself matches the search; 0 for one that is listed
    /// for its space or its panes only, and without a search.
    pub(super) score: f64,
    pub(super) target: ClientNavigatorTarget,
}

#[derive(Debug, Default)]
pub(super) struct ClientNavigatorOverlay {
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    pub(super) selected: Option<ClientNavigatorTarget>,
    pub(super) scroll: usize,
    pub(super) filter: Option<ClientNavigatorFilter>,
    pub(super) purpose: ClientNavigatorPurpose,
    /// The todo editor the link picker was opened from, restored on close.
    pub(super) suspended_todo_edit: Option<Box<super::todo_edit::ClientTodoEditOverlay>>,
    /// Measured once at open over every row, so a query never resizes the box.
    pub(super) content_width: u16,
    pub(super) status_width: u16,
    pub(super) search_use: super::search_use::SearchUseAt,
}

#[derive(Debug)]
pub(super) struct ClientHelpOverlay {
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    pub(super) scroll: usize,
}

#[derive(Debug)]
pub(super) struct ClientGlobalMenuOverlay {
    pub(super) highlighted: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientSettingsSection {
    Theme,
    Indicators,
    Sound,
    Toast,
    PaneLabels,
    Integrations,
}

impl ClientSettingsSection {
    pub(super) const ALL: &[Self] = &[
        Self::Theme,
        Self::Indicators,
        Self::Sound,
        Self::Toast,
        Self::PaneLabels,
        Self::Integrations,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Indicators => "indicators",
            Self::Sound => "sound",
            Self::Toast => "toasts",
            Self::PaneLabels => "pane labels",
            Self::Integrations => "integrations",
        }
    }
}

#[derive(Debug)]
pub(super) struct ClientSettingsOverlay {
    pub(super) section: ClientSettingsSection,
    pub(super) selected: usize,
    pub(super) original_theme_name: String,
    pub(super) original_palette: Palette,
    pub(super) theme_preview: Option<String>,
    pub(super) integrations: Vec<crate::api::schema::IntegrationInfo>,
    pub(super) integration_messages: Vec<String>,
    pub(super) loading_integrations: bool,
    pub(super) installing_integrations: bool,
}

#[derive(Debug)]
pub(super) struct ClientWorktreeCreateOverlay {
    pub(super) source_workspace_id: String,
    pub(super) repo_name: String,
    pub(super) branch: TextEditor,
    pub(super) checkout_path: String,
    pub(super) error: Option<String>,
    pub(super) creating: bool,
}

#[derive(Debug, Clone)]
pub(super) struct ClientWorktreeOpenEntry {
    pub(super) path: String,
    pub(super) branch: Option<String>,
    pub(super) is_linked_worktree: bool,
    pub(super) is_detached: bool,
    pub(super) open_workspace_id: Option<String>,
    pub(super) label: String,
}

impl ClientWorktreeOpenEntry {
    pub(super) fn status_label(&self) -> &'static str {
        if self.open_workspace_id.is_some() {
            "open"
        } else if self.branch.is_some() {
            ""
        } else if self.is_detached && self.is_linked_worktree {
            "detached"
        } else {
            "root"
        }
    }

    pub(super) fn matches_query(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || format!(
                "{} {} {} {}",
                self.label,
                self.branch.as_deref().unwrap_or_default(),
                self.path,
                self.status_label()
            )
            .to_lowercase()
            .contains(&query)
    }
}

#[derive(Debug)]
pub(super) struct ClientWorktreeOpenOverlay {
    pub(super) source_workspace_id: String,
    pub(super) entries: Vec<ClientWorktreeOpenEntry>,
    pub(super) selected: usize,
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    pub(super) error: Option<String>,
    pub(super) opening: bool,
}

impl ClientWorktreeOpenOverlay {
    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.matches_query(&self.query).then_some(index))
            .collect()
    }

    pub(super) fn selected_entry_index(&self) -> Option<usize> {
        let filtered = self.filtered_indices();
        filtered
            .contains(&self.selected)
            .then_some(self.selected)
            .or_else(|| filtered.first().copied())
    }
}

#[derive(Debug)]
pub(super) struct ClientWorktreeRemoveOverlay {
    pub(super) workspace_id: String,
    pub(super) path: String,
    pub(super) error: Option<String>,
    pub(super) removing: bool,
    pub(super) force_confirmation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientContextMenuAction {
    TogglePin,
    Rename,
    /// Open the space icon and colour picker (fork issue 528).
    Appearance,
    /// Hide the name of the machine in the rows of a superspace, or show it.
    ToggleMachineName,
    NewGroup,
    EditGroup,
    RemoveGroup,
    AddMachine,
    Close,
    NewWorktree,
    OpenWorktree,
    RemoveWorktree,
    ToggleGroup,
    NewTab,
    RenamePane,
    ClearPaneName,
    SwapWithFocusedPane,
    SplitRight,
    SplitDown,
    Zoom,
    ToggleRightClickPassthrough,
    ClosePane,
    MarkSpaceRead,
    MarkAllRead,
    /// Split right with the new pane on the n-th core machine of the
    /// target's list (core-phase5 C.5).
    SplitOnMachine(usize),
    /// Of an agent that stopped.
    OpenStopped,
    RemoveStopped,
}

#[derive(Debug)]
pub(super) enum ClientContextMenuTarget {
    /// A row of a machine that is not on screen, with the entries it can do from here.
    Elsewhere {
        endpoint_id: ClientEndpointId,
        row: Box<ClientContextMenuTarget>,
        offered: Vec<ClientContextMenuAction>,
    },
    Workspace {
        workspace_id: String,
        pinned: Option<bool>,
        is_git: bool,
        is_linked_worktree: bool,
        has_worktree_children: bool,
        close_group: bool,
        collapsed: bool,
        /// The space has an unread pane and the endpoint can clear it.
        space_unread: bool,
        /// Any pane is unread and the endpoint can clear it.
        any_unread: bool,
        /// The endpoint advertises `workspace.set_appearance`.
        appearance: bool,
    },
    Tab {
        tab_id: String,
        workspace_id: String,
    },
    /// A superspace of this client, or `all`.
    Superspace {
        choice: super::superspaces::panes::Choice,
        /// Whether its rows go without the name of its machine. `None`: not a choice.
        hides_machine: Option<bool>,
        /// A person made it in the window, and can change it there.
        is_group: bool,
    },
    /// What the header adds, where it has no room for two buttons.
    Add,
    /// An agent that stopped, on any machine.
    Stopped {
        endpoint_id: ClientEndpointId,
        /// The pane id of its row.
        row: String,
        /// Its pane is still there.
        has_pane: bool,
    },
    Agent {
        pane_id: String,
        workspace_id: String,
        pinned: Option<bool>,
        /// Any pane is unread and the endpoint can clear it.
        any_unread: bool,
        /// "Rename pane" is offered. Not in a view for a pane outside the
        /// window's current tab: a view acts only on a pane of that tab
        /// (core-phase5 D7, fork issue 316), so it would be refused.
        rename: bool,
    },
    Pane {
        pane_id: String,
        workspace_id: String,
        source_pane_id: Option<String>,
        has_manual_label: bool,
        right_click_passthrough: bool,
        /// Core machines a split may start on, with their gate (`open`,
        /// `dormant`, a closed class): the Local endpoint's, when it
        /// advertises `spawn_on_machine` (core-phase5 C.5).
        machines: Vec<(String, String)>,
    },
}

#[derive(Debug)]
pub(super) struct ClientContextMenuOverlay {
    pub(super) target: ClientContextMenuTarget,
    pub(super) x: u16,
    pub(super) y: u16,
    pub(super) highlighted: usize,
}

pub(super) struct ClientContextMenuItem {
    pub(super) label: std::borrow::Cow<'static, str>,
    pub(super) action: ClientContextMenuAction,
}

#[derive(Debug)]
pub(super) struct ClientTabCloseConfirmation {
    pub(super) pane_id: Option<String>,
    pub(super) tab_id: String,
    pub(super) workspace: WorkspaceNavigationTarget,
}

/// A close or respawn the server refused without `force` because it would drop
/// open todos or stop a running process. Accepting the confirmation resends
/// exactly this target with `force`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClientForceTarget {
    PaneClose {
        pane_id: String,
    },
    TabClose {
        tab_id: String,
    },
    WorkspaceClose {
        workspace_id: String,
        close_group: bool,
    },
    PaneRespawn {
        pane_id: String,
    },
}

#[derive(Debug)]
pub(super) struct ClientForceConfirmation {
    pub(super) target: ClientForceTarget,
    pub(super) boot_id: String,
    /// The id of the refused request this answers: a view takes the forced
    /// close only as the answer to it (fork issue 317 M3).
    pub(super) confirms: String,
    /// The refusal said the pane is suspended and its old program may still
    /// run: the confirmation then offers the forced respawn as its own choice
    /// and warns that two copies may run (fork issue 424).
    pub(super) waits_for_old_program: bool,
}

#[derive(Debug)]
pub(super) struct ClientConfirmCloseOverlay {
    /// The machine of the space when it is not the one on screen.
    pub(super) elsewhere: Option<ClientEndpointId>,
    pub(super) workspace_id: String,
    pub(super) close_group: bool,
    pub(super) tab_target: Option<ClientTabCloseConfirmation>,
    /// Set when this confirmation answers a server refusal; accepting resends
    /// the refused request with `force` instead of a plain close.
    pub(super) force: Option<ClientForceConfirmation>,
    pub(super) title: String,
    pub(super) detail: String,
}

#[derive(Debug)]
pub(super) enum ClientShellOverlay {
    Onboarding,
    ProductAnnouncement(crate::app::state::ProductAnnouncementState),
    ReleaseNotes(crate::app::state::ReleaseNotesState),
    Rename(ClientRenameOverlay),
    ConfirmClose(ClientConfirmCloseOverlay),
    Help(ClientHelpOverlay),
    Navigator(ClientNavigatorOverlay),
    WorktreeCreate(ClientWorktreeCreateOverlay),
    WorktreeOpen(ClientWorktreeOpenOverlay),
    WorktreeRemove(ClientWorktreeRemoveOverlay),
    ContextMenu(ClientContextMenuOverlay),
    GlobalMenu(ClientGlobalMenuOverlay),
    Settings(ClientSettingsOverlay),
    NotificationCenter(super::notification_center::ClientNotificationCenterOverlay),
    TodoPanel(super::todo_panel::ClientTodoPanelOverlay),
    TodoEdit(super::todo_edit::ClientTodoEditOverlay),
    TodoBoard(super::todo_board::ClientTodoBoardOverlay),
    MovePicker(super::move_picker::ClientMovePickerOverlay),
    Palette(super::palette::ClientPaletteOverlay),
    /// Boxed: its feeds make it the largest overlay by far.
    WorkPanel(Box<super::work_panel::ClientWorkPanelOverlay>),
    /// The space icon and colour picker (fork issue 528).
    SpaceAppearance(super::space_appearance::ClientSpaceAppearanceOverlay),
    /// The search field on top of the sidebar, in use (fork issue 547).
    SidebarSearch(super::sidebar_search::SidebarSearch),
    SuperspacePicker(super::superspaces::picker::SuperspacePicker),
    /// The form that adds a machine to this window (fork issue 653).
    AddMachine(Box<super::add_machine::AddMachineOverlay>),
    /// The form of a group of superspaces, and the question before one goes (fork
    /// issue 706).
    Group(Box<super::superspaces::group::GroupOverlay>),
}

impl ClientShellOverlay {
    pub(super) fn kind(&self) -> ClientShellOverlayKind {
        match self {
            Self::Onboarding => ClientShellOverlayKind::Onboarding,
            Self::ProductAnnouncement(_) => ClientShellOverlayKind::ProductAnnouncement,
            Self::ReleaseNotes(_) => ClientShellOverlayKind::ReleaseNotes,
            Self::Rename(_) => ClientShellOverlayKind::Rename,
            Self::ConfirmClose(_) => ClientShellOverlayKind::ConfirmClose,
            Self::Help(_) => ClientShellOverlayKind::Help,
            Self::Navigator(_) => ClientShellOverlayKind::Navigator,
            Self::WorktreeCreate(_) => ClientShellOverlayKind::WorktreeCreate,
            Self::WorktreeOpen(_) => ClientShellOverlayKind::WorktreeOpen,
            Self::WorktreeRemove(_) => ClientShellOverlayKind::WorktreeRemove,
            Self::ContextMenu(_) => ClientShellOverlayKind::ContextMenu,
            Self::GlobalMenu(_) => ClientShellOverlayKind::GlobalMenu,
            Self::Settings(_) => ClientShellOverlayKind::Settings,
            Self::NotificationCenter(_) => ClientShellOverlayKind::NotificationCenter,
            Self::TodoPanel(_) => ClientShellOverlayKind::TodoPanel,
            Self::TodoEdit(_) => ClientShellOverlayKind::TodoEdit,
            Self::TodoBoard(_) => ClientShellOverlayKind::TodoBoard,
            Self::MovePicker(_) => ClientShellOverlayKind::MovePicker,
            Self::Palette(_) => ClientShellOverlayKind::Palette,
            Self::WorkPanel(_) => ClientShellOverlayKind::WorkPanel,
            Self::SpaceAppearance(_) => ClientShellOverlayKind::SpaceAppearance,
            Self::SidebarSearch(_) => ClientShellOverlayKind::SidebarSearch,
            Self::SuperspacePicker(_) => ClientShellOverlayKind::SuperspacePicker,
            Self::AddMachine(_) => ClientShellOverlayKind::AddMachine,
            Self::Group(_) => ClientShellOverlayKind::Group,
        }
    }
}

#[derive(Debug)]
pub(super) enum PendingEndpointKind {
    ApplicationScroll {
        generation: u64,
    },
    Generic,
    LayoutPreset {
        name: &'static str,
    },
    ProductAnnouncementDismiss {
        version: String,
        id: String,
    },
    ReleaseNotesDismiss,
    PopupCommand,
    ReloadConfig,
    IntegrationList,
    IntegrationInstall,
    PrepareWorktreeCreate {
        workspace_id: String,
    },
    PrepareWorktreeOpen {
        workspace_id: String,
    },
    PrepareWorktreeRemove {
        workspace_id: String,
    },
    WorktreeCreate,
    WorktreeOpen,
    WorktreeRemove {
        forced: bool,
    },
    SelectionCopy {
        endpoint_id: ClientEndpointId,
    },
    PaneScroll {
        pane_id: String,
        serial: u64,
    },
    WordSelection {
        pane_id: String,
        absolute_row: u32,
        generation: u64,
    },
    PaneLinkResolve {
        target: super::link_hover::LinkHoverTarget,
    },
    PaneLinkActivate {
        pane_id: String,
        inner_rect: Rect,
        fallback_events: Vec<crossterm::event::MouseEvent>,
    },
    CopyMotion {
        pane_id: String,
        origin: crate::api::schema::PaneTextPoint,
        session_generation: u64,
    },
    NotificationList {
        summary: (usize, usize, u64),
    },
    NotificationMutation,
    TodoList {
        pane_id: String,
        revision: Option<u64>,
        panes: u64,
    },
    /// `todo.list` with no pane: every pane's todos, for the board. `key` is
    /// the snapshot's todo state the request was made against.
    TodoBoardList {
        key: u64,
    },
    /// The work panel's three lists: `issue.list`, `task.list`, `ask.list`.
    WorkIssues {
        offset: u32,
    },
    /// The pane's repo's issues, for "this repo".
    WorkRepoIssues,
    WorkTasks,
    WorkAsks,
    /// The `ask.answer_task` a done or not-doing key sent: what to say when it ends.
    WorkAskAnswer {
        title: String,
        answer: crate::api::schema::AskTaskAnswer,
        take_back: bool,
    },
    TodoMutation {
        pane_id: String,
    },
    TodoSave {
        pane_id: String,
        todo_id: Option<u64>,
        follow: Option<String>,
    },
    PaneMove,
    /// An action on a row of a machine that is not on screen.
    Elsewhere {
        endpoint_id: ClientEndpointId,
    },
    /// `agent.message` from the command bar.
    AgentMessage,
    CopySearch {
        pane_id: String,
        origin: crate::api::schema::PaneTextPoint,
        query: String,
        direction: crate::api::schema::PaneCopySearchDirection,
        repeat: bool,
        generation: u64,
        session_generation: u64,
    },
}

pub(super) struct PendingEndpointRequest {
    pub(super) boot_id: String,
    pub(super) method_name: String,
    pub(super) confirmation_workspace_id: Option<String>,
    pub(super) force_target: Option<ClientForceTarget>,
    pub(super) kind: PendingEndpointKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ClientEndpointNoticeKind {
    Unsupported,
    Rejected,
    Timeout,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ClientEndpointNoticeKey {
    pub(super) boot_id: String,
    pub(super) kind: ClientEndpointNoticeKind,
    pub(super) code: String,
}

pub(super) struct ClientVisibleEndpointNotice {
    pub(super) key: ClientEndpointNoticeKey,
    pub(super) title: String,
    pub(super) body: String,
    pub(super) deadline: std::time::Instant,
}

pub(crate) struct ClientShellEndpointError {
    pub code: Option<String>,
    pub message: String,
}

pub(crate) enum ClientShellNotificationEffect {
    Sound {
        sound: crate::sound::Sound,
        agent: Option<String>,
    },
    Terminal {
        title: String,
        body: Option<String>,
    },
    System {
        title: String,
        body: Option<String>,
        #[cfg(windows)]
        target: Option<ClientSystemNotificationTarget>,
    },
}

#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClientSystemNotificationTarget {
    pub(crate) endpoint_id: ClientEndpointId,
    pub(crate) boot_id: String,
    pub(crate) pane_id: String,
}

pub(super) struct ClientPendingNotification {
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) event: SemanticNotification,
    pub(super) deadline: std::time::Instant,
    pub(super) expires_at: std::time::Instant,
    pub(super) validate_state: bool,
}

pub(super) struct ClientVisibleNotification {
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) event: SemanticNotification,
    pub(super) deadline: Option<std::time::Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClientInputTarget {
    Pane(String),
    Popup(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClientInputContext {
    pub(super) mode: ClientShellMode,
    pub(super) copy_pane_id: Option<String>,
    pub(super) application_scroll_generation: Option<u64>,
    pub(super) overlay: Option<ClientShellOverlayKind>,
    pub(super) popup_terminal_id: Option<String>,
    pub(super) popup_pending: bool,
    pub(super) retained_selection: bool,
}

type ClientInputLeases = crate::input::InputLeaseTable<u8, ClientInputContext, ClientInputTarget>;

#[derive(Clone, Debug)]
pub(super) struct ClientPaneClick {
    pub(super) pane_id: String,
    pub(super) viewport_row: u16,
    pub(super) col: u16,
    pub(super) at: std::time::Instant,
}

impl ClientPaneClick {
    pub(super) fn is_double_click_for(&self, next: &Self) -> bool {
        self.pane_id == next.pane_id
            && next.at.duration_since(self.at) <= std::time::Duration::from_millis(350)
            && self.viewport_row.abs_diff(next.viewport_row) <= 1
            && self.col.abs_diff(next.col) <= 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientSelectionAutoscrollDirection {
    Up,
    Down,
}

#[derive(Clone, Debug)]
pub(super) struct ClientSelectionAutoscroll {
    pub(super) pane_id: String,
    pub(super) direction: ClientSelectionAutoscrollDirection,
    pub(super) last_mouse_column: u16,
    pub(super) last_mouse_row: u16,
    pub(super) inner_rect: Rect,
    pub(super) offset_from_bottom: usize,
    pub(super) max_offset_from_bottom: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientCopySelection {
    Character {
        anchor: crate::api::schema::PaneTextPoint,
    },
    Linewise {
        anchor_row: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClientCopySearchPrompt {
    pub(super) direction: crate::api::schema::PaneCopySearchDirection,
    pub(super) query: TextEditor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClientCopyOperation {
    Motion(crate::api::schema::PaneCopyMotion),
    Search {
        query: String,
        direction: crate::api::schema::PaneCopySearchDirection,
        repeat: bool,
    },
}

pub(super) struct ClientCopySearchResult {
    pub(super) content_revision: u64,
    pub(super) matches: Vec<crate::api::schema::PaneTextRange>,
    pub(super) total: u64,
    pub(super) current: Option<usize>,
    pub(super) current_global: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClientCopyModeState {
    pub(super) pane_id: String,
    pub(super) content_revision: u64,
    pub(super) geometry: (u16, u16),
    pub(super) alternate_screen_active: bool,
    pub(super) cursor: crate::api::schema::PaneTextPoint,
    pub(super) offset_from_bottom: usize,
    pub(super) max_offset_from_bottom: usize,
    pub(super) entry_offset_from_bottom: usize,
    pub(super) selection: Option<ClientCopySelection>,
    pub(super) search_prompt: Option<ClientCopySearchPrompt>,
    pub(super) search_query: String,
    pub(super) search_direction: Option<crate::api::schema::PaneCopySearchDirection>,
    pub(super) search_matches: Vec<crate::api::schema::PaneTextRange>,
    pub(super) search_total: u64,
    pub(super) search_current: Option<usize>,
    pub(super) search_current_global: Option<u64>,
    pub(super) search_generation: u64,
    pub(super) copy_after_search: bool,
}

pub(crate) struct ClientShellState {
    /// The core machines of this Mac's Herdr Core that herdr links, with
    /// their gates, offered for a split when Local advertises
    /// `spawn_on_machine` (core-phase5 C.5).
    pub(super) local_core_machines: Vec<(String, String)>,
    /// Endpoints that advertised `spawn_on_machine`.
    pub(super) spawn_on_machine_endpoints: HashSet<ClientEndpointId>,
    /// Endpoints that take the actions of their rows while another machine is on screen.
    pub(super) inactive_method_endpoints: HashSet<ClientEndpointId>,
    /// Ephemeral presentation cursor for the next-layout action; presets mutate server state.
    pub(super) layout_cycle_index: usize,
    pub(super) application_scroll: Option<super::application_scroll::ClientApplicationScroll>,
    pub(super) next_application_scroll_generation: u64,
    pub(super) retired_scroll_keys: HashSet<crate::input::InputLeaseKey<u8>>,
    pub(super) pending_application_scroll_cancellations: Vec<(ClientEndpointId, String)>,
    pub(super) endpoint_versions: HashMap<ClientEndpointId, String>,
    pub(super) pane_labels_until: Option<std::time::Instant>,
    /// Deadline of the open repeat window after a prefix pane move; client-only.
    pub(super) repeat_until: Option<std::time::Instant>,
    pub(super) pane_labels_explicit: bool,
    /// The pane a digit just focused in resize mode, until the server's snapshot shows the
    /// focus moved: the next resize key must act on it, not on the focus the snapshot still has.
    pub(super) resize_focus: Option<String>,
    pub(super) machine_diagnostics: super::machine_diagnostics::MachineDiagnostics,
    pub(super) config: ClientShellConfig,
    pub(super) snapshot: Option<Box<ClientShellSnapshot>>,
    pub(super) active_snapshot_generation: Option<u64>,
    pub(super) pane_surface_generation: Option<u64>,
    pub(super) pane_surface: Option<PaneSurfaceFrame>,
    /// A future projection surface waits here until its matching snapshot arrives. The visible
    /// pane surface always remains an exact snapshot pair.
    pub(super) pending_pane_surface: Option<PaneSurfaceFrame>,
    pub(super) graphics: crate::kitty_graphics::surface::ClientState,
    pub(super) graphics_cell_size: crate::kitty_graphics::HostCellSize,
    pub(super) popup_terminal_id: Option<String>,
    /// The popup's text facts, from a server that sends them (fork issue 712).
    pub(super) popup_pane: Option<crate::protocol::PaneSurfacePane>,
    /// The prefix over a popup, until the next key tells whose it is.
    pub(super) popup_prefix: Option<crate::input::TerminalKey>,
    pub(super) sidebar_collapsed: bool,
    pub(super) sidebar_collapsed_manual: bool,
    pub(super) sidebar_width: u16,
    pub(super) sidebar_width_manual: bool,
    pub(super) sidebar_section_split: f32,
    pub(super) sidebar_section_split_manual: bool,
    pub(super) agent_panel_sort_manual: bool,
    pub(super) last_sidebar_divider_click: Option<std::time::Instant>,
    pub(super) last_status_click: Option<std::time::Instant>,
    pub(super) zero_peek: Option<super::zero_peek::ZeroPeek>,
    /// The zero space that a peek just left; the server may still show it.
    pub(super) zero_peek_left: Option<super::zero_peek::Space>,
    pub(super) shown_spaces: super::zero_peek::ShownSpaces,
    pub(super) chrome_drag: Option<ClientChromeDrag>,
    pub(super) workspace_press: Option<ClientWorkspacePress>,
    pub(super) tab_press: Option<ClientTabPress>,
    pub(super) collapsed_groups: HashSet<String>,
    pub(super) remote_collapsed_groups: HashMap<ClientEndpointId, HashSet<String>>,
    pub(super) workspace_scroll: usize,
    pub(super) agent_scroll: usize,
    pub(super) pending_agent_reveal: Option<(ClientEndpointId, String)>,
    pub(super) tab_scroll: usize,
    pub(super) mobile_switcher_scroll: usize,
    pub(super) reveal_focused_workspace: bool,
    pub(super) reveal_mobile_workspace: bool,
    pub(super) mobile_switcher_suspended: bool,
    pub(super) reveal_focused_tab: bool,
    pub(super) last_tab_bar_width: Option<u16>,
    pub(super) last_composed_size: Option<(u16, u16)>,
    pub(super) last_composed_at: Option<std::time::Instant>,
    /// The chrome in the frame composed last; none when a mode bar covers a part of it.
    pub(super) drawn_chrome: Option<super::activity::DrawnChrome>,
    pub(super) activity_deadline: Option<std::time::Instant>,
    /// When the row of a machine that is away shows something else. `None` while
    /// none is.
    pub(super) ghost_deadline: Option<std::time::Instant>,
    pub(super) pane_note: Option<super::pane_note::PaneNote>,
    /// Since when the machine was lost into which the person typed.
    pub(super) typed_into_loss: Option<(ClientEndpointId, std::time::Instant)>,
    pub(super) member_file: super::remembered::MemberFile,
    pub(super) selection_repaint_deadline: Option<std::time::Instant>,
    pub(super) hits: ShellHitMap,
    pub(super) endpoints: Vec<ClientShellEndpoint>,
    pub(super) active_endpoint_id: ClientEndpointId,
    pub(super) collapsed_endpoints: HashSet<ClientEndpointId>,
    pub(super) mode: ClientShellMode,
    pub(super) navigate_workspace_id: Option<WorkspaceNavigationTarget>,
    pub(super) pending_workspace_highlight: Option<PendingWorkspaceHighlight>,
    pub(super) reveal_navigation_workspace: bool,
    pub(super) overlay: Option<ClientShellOverlay>,
    /// What the add-machine form asks the client loop to do.
    pub(super) machine_requests: Vec<crate::client::machine_setup::MachineRequest>,
    pub(super) shown_panes: super::last_pane::ShownPanes,
    pub(super) superspace_panes: super::superspaces::panes::SuperspacePanes,
    pub(super) pane_mouse_gesture: Option<ClientPaneMouseGesture>,
    pub(super) link_hover: Option<super::link_hover::LinkHover>,
    pub(super) url_click_consumes_until_up: bool,
    /// The host terminal reports key releases (Kitty event types), so text
    /// presses can be tracked until their release arrives.
    pub(super) host_reports_key_releases: bool,
    /// The host tty's erase character is `^H`: a raw 0x08 is Backspace, not
    /// Ctrl+H (MobaXterm, PuTTY-style terminals; tmux reads VERASE the same way).
    pub(super) host_erase_is_ctrl_h: bool,
    /// The focused pane asks for every key as an escape code, so Herdr pushed
    /// report-all to the host; plain text input then reaches it as text.
    pub(super) host_reports_all_keys: bool,
    pub(super) replaying_url_click: bool,
    pub(super) selection: Option<crate::selection::Selection<String>>,
    pub(super) last_pane_click: Option<ClientPaneClick>,
    pub(super) selection_autoscroll: Option<ClientSelectionAutoscroll>,
    pub(super) selection_autoscroll_deadline: Option<std::time::Instant>,
    /// Wheel rows `ui.smooth_scroll` still has to send, and when the next
    /// step is due.
    pub(super) wheel_glide: Option<super::wheel_glide::ClientWheelGlide>,
    pub(super) wheel_glide_deadline: Option<std::time::Instant>,
    pub(super) selection_highlight_clear_deadline: Option<std::time::Instant>,
    pub(super) word_selection_gesture: Option<ClientWordSelection>,
    pub(super) word_selection_generation: u64,
    pub(super) copy_mode: Option<ClientCopyModeState>,
    pub(super) copy_session_generation: u64,
    pub(super) copy_operation_in_flight: bool,
    pub(super) copy_operation_queue: VecDeque<ClientCopyOperation>,
    pub(super) copy_input_queue: VecDeque<crate::input::TerminalKey>,
    pub(super) next_scroll_serial: u64,
    pub(super) pane_scroll_in_flight: HashMap<String, u64>,
    pub(super) pane_scroll_queued: HashMap<String, usize>,
    pub(super) pane_scroll_targets: HashMap<String, usize>,
    pub(super) copy_feedback: Option<super::feedback::ClientCopyFeedback>,
    pub(super) clipboard_origins: HashMap<
        ClientEndpointId,
        (
            Option<u64>,
            crate::protocol::endpoint::EndpointClipboardOrigin,
        ),
    >,
    pub(super) copy_feedback_deadline: Option<std::time::Instant>,
    /// The pane a selection copy came from, held until the clipboard write it
    /// asked for has run, so the toast is anchored to it only once the write
    /// went through.
    pub(super) pending_copy_source: Option<(String, ClientEndpointId)>,
    pub(super) host_mouse_pixels: Option<crate::input::mouse::HostPixels>,
    /// The pointer is on a pane's scrollbar, see `wants_host_pixels`.
    pub(super) pane_scrollbar_hovered: bool,
    pub(super) input_leases: ClientInputLeases,
    pub(super) scroll_entry_repeats:
        HashMap<crate::input::InputLeaseKey<u8>, crate::input::KeybindAction>,
    pub(super) popup_pending: bool,
    pub(super) popup_pending_deadline: Option<std::time::Instant>,
    pub(super) switch_hold: super::switch_hold::SwitchHold,
    pub(super) next_request_id: u64,
    pub(super) pending_requests: HashMap<String, PendingEndpointRequest>,
    pub(super) pending_integration_installs: usize,
    pub(super) pending_notifications: Vec<ClientPendingNotification>,
    pub(super) visible_notification: Option<ClientVisibleNotification>,
    pub(super) queued_notifications: VecDeque<ClientVisibleNotification>,
    pub(super) endpoint_notice_seen: HashSet<ClientEndpointNoticeKey>,
    pub(super) visible_endpoint_notice: Option<ClientVisibleEndpointNotice>,
    pub(super) outer_focused: Option<bool>,
    pub(super) ascii_input_source_active: bool,
    pub(super) pending_input_source_changes: Vec<bool>,
    pub(super) host_appearance: Option<crate::terminal_theme::HostAppearance>,
    pub(super) host_appearance_explicit: bool,
    pub(super) host_theme: crate::terminal_theme::TerminalTheme,
    pub(super) local_config_diagnostic: Option<String>,
    pub(super) config_diagnostic: Option<String>,
    pub(super) endpoint_error: Option<String>,
    pub(super) endpoint_error_deadline: Option<std::time::Instant>,
    pub(super) dismissed_product_announcement: Option<(String, String)>,
    /// What a search ranks by next to the match: opens and picks.
    pub(super) search_use: super::search_use::SearchUse,
    pub(super) focus_rest: super::search_use::FocusRest,
}

pub(super) fn product_announcement_state(
    announcement: &crate::protocol::ClientShellProductAnnouncement,
) -> crate::app::state::ProductAnnouncementState {
    crate::app::state::ProductAnnouncementState {
        version: announcement.version.clone(),
        id: announcement.id.clone(),
        title: announcement.title.clone(),
        body: announcement.body.clone(),
        scroll: 0,
        preview: announcement.preview,
    }
}

pub(super) fn release_notes_state(
    notes: &crate::protocol::ClientShellReleaseNotes,
) -> crate::app::state::ReleaseNotesState {
    crate::app::state::ReleaseNotesState {
        version: notes.version.clone(),
        body: notes.body.clone(),
        scroll: 0,
        preview: notes.preview,
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct WorkspaceEntry {
    pub(super) pin_rank: Option<usize>,
    pub(super) visible_index: usize,
    pub(super) group_collapsed: Option<bool>,
    pub(super) index: usize,
    pub(super) indented: bool,
    pub(super) last_child: bool,
}

impl WorkspaceEntry {
    /// The `visible_index` of a row that has no jump number.
    pub(super) const UNNUMBERED: usize = usize::MAX;
    /// The `visible_index` of the space numbered 0 (fork issue 550).
    pub(super) const ZERO: usize = crate::config::ZERO_SPACE_INDEX;
}

impl ClientShellState {
    pub(crate) fn new(mut config: ClientShellConfig) -> Self {
        let preferences = config.preferences.clone();
        let local_config_diagnostic = config.startup_config_diagnostic.take();
        let overlay = config
            .startup_onboarding
            .then_some(ClientShellOverlay::Onboarding);
        let sidebar_collapsed = preferences
            .sidebar_collapsed
            .unwrap_or(config.sidebar_start_collapsed);
        let (min_width, max_width) = crate::config::validated_sidebar_bounds(
            config.sidebar_min_width,
            config.sidebar_max_width,
        )
        .unwrap_or((18, 36));
        let sidebar_width = preferences
            .sidebar_width
            .unwrap_or(config.sidebar_width)
            .clamp(min_width, max_width);
        let sidebar_section_split = preferences
            .sidebar_section_split
            .filter(|split| split.is_finite())
            .map(|split| split.clamp(0.1, 0.9))
            .unwrap_or(0.5);
        if let Some(sort) = preferences.agent_panel_sort {
            config.agent_panel_sort = sort;
        }
        config.idle_agents_open = preferences.idle_agents_open;
        config.superspaces.restore(super::superspaces::Kept {
            chosen: preferences.superspace,
            folded: preferences.superspaces_folded,
            looks: preferences.superspace_looks,
            hidden_machines: preferences.superspace_hidden_machines,
        });
        let mut remote_collapsed_groups = HashMap::<ClientEndpointId, HashSet<String>>::new();
        for saved in preferences.remote_collapsed_groups {
            let Ok(profile_id) = crate::client::endpoint::ProfileId::parse(saved.profile_id) else {
                continue;
            };
            remote_collapsed_groups
                .entry(ClientEndpointId::Ssh(profile_id))
                .or_default()
                .extend(saved.collapsed_groups);
        }
        let search_use = config
            .preferences_path
            .as_deref()
            .map(|path| super::search_use::SearchUse::load(&super::search_use::path_beside(path)))
            .unwrap_or_default();
        let mut state = Self {
            layout_cycle_index: 0,
            machine_diagnostics: Default::default(),
            application_scroll: None,
            next_application_scroll_generation: 0,
            retired_scroll_keys: HashSet::new(),
            pending_application_scroll_cancellations: Vec::new(),
            config,
            snapshot: None,
            active_snapshot_generation: None,
            pane_surface_generation: None,
            pane_surface: None,
            pending_pane_surface: None,
            graphics: crate::kitty_graphics::surface::ClientState::new(),
            graphics_cell_size: crate::kitty_graphics::HostCellSize {
                width_px: 1,
                height_px: 1,
            },
            popup_terminal_id: None,
            popup_pane: None,
            popup_prefix: None,
            sidebar_collapsed,
            sidebar_collapsed_manual: preferences.sidebar_collapsed.is_some(),
            sidebar_width,
            sidebar_width_manual: preferences.sidebar_width.is_some(),
            sidebar_section_split,
            sidebar_section_split_manual: preferences.sidebar_section_split.is_some(),
            agent_panel_sort_manual: preferences.agent_panel_sort.is_some(),
            last_sidebar_divider_click: None,
            last_status_click: None,
            zero_peek: None,
            zero_peek_left: None,
            shown_spaces: Default::default(),
            chrome_drag: None,
            workspace_press: None,
            tab_press: None,
            collapsed_groups: preferences.collapsed_groups.into_iter().collect(),
            remote_collapsed_groups,
            workspace_scroll: 0,
            agent_scroll: 0,
            pending_agent_reveal: None,
            tab_scroll: 0,
            mobile_switcher_scroll: 0,
            reveal_focused_workspace: true,
            reveal_mobile_workspace: false,
            mobile_switcher_suspended: false,
            reveal_focused_tab: true,
            last_tab_bar_width: None,
            last_composed_size: None,
            last_composed_at: None,
            drawn_chrome: None,
            endpoint_versions: HashMap::new(),
            pane_labels_until: None,
            repeat_until: None,
            pane_labels_explicit: false,
            resize_focus: None,
            activity_deadline: None,
            ghost_deadline: None,
            member_file: Default::default(),
            pane_note: None,
            typed_into_loss: None,
            selection_repaint_deadline: None,
            hits: ShellHitMap::default(),
            endpoints: vec![local_endpoint()],
            active_endpoint_id: ClientEndpointId::Local,
            local_core_machines: Vec::new(),
            spawn_on_machine_endpoints: HashSet::new(),
            inactive_method_endpoints: HashSet::new(),
            collapsed_endpoints: HashSet::new(),
            mode: ClientShellMode::Terminal,
            navigate_workspace_id: None,
            pending_workspace_highlight: None,
            reveal_navigation_workspace: false,
            overlay,
            machine_requests: Vec::new(),
            shown_panes: Default::default(),
            superspace_panes: Default::default(),
            pane_mouse_gesture: None,
            link_hover: None,
            url_click_consumes_until_up: false,
            host_reports_key_releases: false,
            host_erase_is_ctrl_h: false,
            host_reports_all_keys: false,
            replaying_url_click: false,
            selection: None,
            last_pane_click: None,
            selection_autoscroll: None,
            selection_autoscroll_deadline: None,
            wheel_glide: None,
            wheel_glide_deadline: None,
            selection_highlight_clear_deadline: None,
            word_selection_gesture: None,
            word_selection_generation: 0,
            copy_mode: None,
            copy_session_generation: 0,
            copy_operation_in_flight: false,
            copy_operation_queue: VecDeque::new(),
            copy_input_queue: VecDeque::new(),
            next_scroll_serial: 0,
            pane_scroll_in_flight: HashMap::new(),
            pane_scroll_queued: HashMap::new(),
            pane_scroll_targets: HashMap::new(),
            copy_feedback: None,
            clipboard_origins: HashMap::new(),
            copy_feedback_deadline: None,
            pending_copy_source: None,
            host_mouse_pixels: None,
            pane_scrollbar_hovered: false,
            input_leases: ClientInputLeases::default(),
            scroll_entry_repeats: HashMap::new(),
            popup_pending: false,
            popup_pending_deadline: None,
            switch_hold: Default::default(),
            next_request_id: 1,
            pending_requests: HashMap::new(),
            pending_integration_installs: 0,
            pending_notifications: Vec::new(),
            visible_notification: None,
            queued_notifications: VecDeque::new(),
            endpoint_notice_seen: HashSet::new(),
            visible_endpoint_notice: None,
            outer_focused: None,
            ascii_input_source_active: false,
            pending_input_source_changes: Vec::new(),
            host_appearance: None,
            host_appearance_explicit: false,
            host_theme: crate::terminal_theme::TerminalTheme::default(),
            config_diagnostic: local_config_diagnostic.clone(),
            local_config_diagnostic,
            endpoint_error: None,
            endpoint_error_deadline: None,
            dismissed_product_announcement: None,
            search_use,
            focus_rest: Default::default(),
        };
        state.refresh_superspaces();
        state
    }

    pub(super) fn resume_mobile_switcher_if_ready(&mut self) -> bool {
        if !self.mobile_switcher_suspended || self.overlay.is_some() {
            return false;
        }
        self.mobile_switcher_suspended = false;
        if self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_workspace_id.as_ref())
            .is_some()
        {
            self.mode = self.copy_or_terminal_mode();
            self.navigate_workspace_id = None;
        } else {
            self.mode = ClientShellMode::Navigate;
        }
        true
    }

    pub(super) fn mobile_layout_active(&self) -> bool {
        self.last_composed_size
            .is_some_and(|(cols, rows)| !self.layout(cols, rows).mobile_header.is_empty())
    }

    pub(super) fn collapsed_groups_for_endpoint(
        &self,
        endpoint_id: &ClientEndpointId,
    ) -> Option<&HashSet<String>> {
        if endpoint_id.is_local() {
            Some(&self.collapsed_groups)
        } else {
            self.remote_collapsed_groups.get(endpoint_id)
        }
    }

    pub(super) fn group_is_collapsed(&self, endpoint_id: &ClientEndpointId, key: &str) -> bool {
        self.collapsed_groups_for_endpoint(endpoint_id)
            .is_some_and(|groups| groups.contains(key))
    }

    pub(super) fn toggle_collapsed_group(&mut self, endpoint_id: &ClientEndpointId, key: String) {
        let groups = if endpoint_id.is_local() {
            &mut self.collapsed_groups
        } else {
            self.remote_collapsed_groups
                .entry(endpoint_id.clone())
                .or_default()
        };
        if !groups.remove(&key) {
            groups.insert(key);
        }
    }

    pub(super) fn navigation_workspace_entries(
        &self,
        snapshot: &ClientShellSnapshot,
    ) -> Vec<WorkspaceEntry> {
        let collapsed = self
            .collapsed_groups_for_endpoint(&self.active_endpoint_id)
            .filter(|_| !self.mobile_layout_active());
        let mut endpoints = self.endpoints.iter();
        let active = endpoints.find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id);
        let held = active.and_then(|active| active.held(self.shown_superspace()));
        super::list_order::held_spaces(snapshot, &self.config, collapsed, held)
    }

    /// The superspace that filters the lists. The narrow layout lists everything.
    pub(super) fn shown_superspace(&self) -> Option<usize> {
        let narrow = self.mobile_layout_active();
        self.config.superspaces.shown(narrow)?.chosen()
    }

    pub(super) fn reveal_workspace(&mut self, workspace_id: &str) {
        if self
            .hits
            .workspaces
            .iter()
            .any(|hit| hit.workspace_id == workspace_id)
        {
            return;
        }
        let target = if let Some(rows) = self.lists().merged_spaces() {
            rows.iter().position(|row| {
                self.endpoints[row.machine.index].endpoint_id == self.active_endpoint_id
                    && row.workspace().workspace_id == workspace_id
            })
        } else {
            self.snapshot.as_deref().and_then(|snapshot| {
                self.navigation_workspace_entries(snapshot)
                    .iter()
                    .position(|entry| snapshot.workspaces[entry.index].workspace_id == workspace_id)
            })
        };
        if let Some(target) = target {
            self.workspace_scroll = target.min(self.hits.workspace_max_scroll);
        }
    }

    pub(super) fn layout(&self, cols: u16, rows: u16) -> ClientShellLayout {
        self.config.layout(
            cols,
            rows,
            self.sidebar_collapsed,
            self.focused_tab_count(),
            self.sidebar_width,
        )
    }

    pub(crate) fn surface_size(&self, cols: u16, rows: u16) -> ClientSurfaceSize {
        let surface = self.layout(cols, rows).pane_surface;
        ClientSurfaceSize {
            cols: surface.width.max(1),
            rows: surface.height.max(1),
        }
    }

    pub(super) fn reset_endpoint_projection(&mut self) {
        self.end_application_scroll_projection();
        self.scroll_entry_repeats.clear();
        if self.mode == ClientShellMode::Scroll {
            self.mode = ClientShellMode::Terminal;
        }
        self.hits = ShellHitMap::default();
        self.pane_note = None;
        self.pane_surface = None;
        self.pending_pane_surface = None;
        self.input_leases = ClientInputLeases::default();
        self.restore_retired_scroll_leases();
        self.popup_terminal_id = None;
        self.popup_pane = None;
        self.popup_prefix = None;
        self.chrome_drag = None;
        self.workspace_press = None;
        self.tab_press = None;
        self.workspace_scroll = 0;
        self.agent_scroll = 0;
        self.config.follow_agent = true;
        self.config.follow_workspace = true;
        self.tab_scroll = 0;
        self.mobile_switcher_scroll = 0;
        self.reveal_focused_workspace = true;
        self.reveal_mobile_workspace = false;
        self.mobile_switcher_suspended = false;
        self.reveal_focused_tab = true;
        self.last_tab_bar_width = None;
        self.last_composed_size = None;
        self.last_composed_at = None;
        self.selection_repaint_deadline = None;
        self.pending_requests
            .retain(|_, pending| matches!(pending.kind, PendingEndpointKind::Elsewhere { .. }));
        self.pane_scroll_in_flight.clear();
        self.pane_scroll_queued.clear();
        self.pane_scroll_targets.clear();
        self.popup_pending = false;
        self.popup_pending_deadline = None;
        self.pending_integration_installs = 0;
        self.endpoint_notice_seen.clear();
        self.visible_endpoint_notice = None;
        self.endpoint_error = None;
        self.endpoint_error_deadline = None;
        self.navigate_workspace_id = None;
        self.pending_workspace_highlight = None;
        // These forms are about the window, not about the machine it shows.
        self.overlay = match self.config.startup_onboarding {
            true => Some(ClientShellOverlay::Onboarding),
            false => (self.overlay.take()).filter(|overlay| {
                use ClientShellOverlay::{AddMachine, Group};
                matches!(overlay, AddMachine(_) | Group(_))
            }),
        };
        self.pane_mouse_gesture = None;
        self.link_hover = None;
        self.url_click_consumes_until_up = false;
        self.replaying_url_click = false;
        self.selection = None;
        self.last_pane_click = None;
        self.selection_autoscroll = None;
        self.selection_autoscroll_deadline = None;
        self.stop_wheel_glide();
        self.selection_highlight_clear_deadline = None;
        self.word_selection_gesture = None;
        self.copy_mode = None;
        if self.mode == ClientShellMode::Copy {
            self.mode = ClientShellMode::Terminal;
        }
        self.reset_copy_pipeline();
        self.copy_feedback = None;
        self.clipboard_origins.clear();
        self.copy_feedback_deadline = None;
        self.host_mouse_pixels = None;
        self.dismissed_product_announcement = None;
    }

    pub(super) fn apply_active_snapshot(
        &mut self,
        mut snapshot: Box<ClientShellSnapshot>,
        generation: Option<u64>,
    ) {
        snapshot
            .commands
            .retain(|command| command.action != crate::protocol::ClientShellCommandAction::Unknown);
        let graphics_scope = match &self.active_endpoint_id {
            // Local direct uploads use image IDs authored by the server from its boot ID.
            ClientEndpointId::Local => snapshot.boot_id.clone(),
            endpoint_id => format!("{}:{}", endpoint_id.storage_key(), snapshot.boot_id),
        };
        let endpoint_boot_changed =
            self.snapshot.is_some() && self.graphics.scope() != graphics_scope;
        let generation_changed = self.active_snapshot_generation != generation;
        if !endpoint_boot_changed
            && !generation_changed
            && self.snapshot.as_ref().is_some_and(|current| {
                current.boot_id == snapshot.boot_id && snapshot.revision < current.revision
            })
        {
            return;
        }
        // Screen revisions restart per connection. Keep the displayed surface for selection
        // content comparisons, but retire speculative frames from the old connection.
        if generation_changed {
            self.pending_pane_surface = None;
        }
        // A digit's focus holds until the server shows it, or its pane is gone. An older focus
        // change arriving first (2 then 3, fast) must not drop the newer pick.
        if self.resize_focus.as_ref().is_some_and(|pane_id| {
            snapshot.focused_pane_id.as_ref() == Some(pane_id)
                || !snapshot.panes.iter().any(|pane| &pane.pane_id == pane_id)
        }) {
            self.resize_focus = None;
        }
        self.active_snapshot_generation = generation;
        self.graphics.set_scope(&graphics_scope);
        let command_bindings_changed = self.snapshot.as_ref().is_none_or(|current| {
            current.commands.len() != snapshot.commands.len()
                || current
                    .commands
                    .iter()
                    .zip(&snapshot.commands)
                    .any(|(left, right)| {
                        left.binding_labels != right.binding_labels || left.action != right.action
                    })
        });
        let endpoint_profile_changed = self.snapshot.as_ref().is_none_or(|current| {
            current.server_keybindings_toml != snapshot.server_keybindings_toml
        });
        let snapshot_keybindings_changed = match self.config.keybinding_source {
            ClientShellKeybindingSource::Local => self
                .snapshot
                .as_ref()
                .is_none_or(|current| current.commands != snapshot.commands),
            ClientShellKeybindingSource::Endpoint => {
                endpoint_profile_changed
                    || self
                        .snapshot
                        .as_ref()
                        .is_none_or(|current| current.commands != snapshot.commands)
            }
            ClientShellKeybindingSource::RemoteLocal => false,
        };
        let active_keymap_changed = match self.config.keybinding_source {
            ClientShellKeybindingSource::Local => command_bindings_changed,
            ClientShellKeybindingSource::Endpoint => {
                endpoint_profile_changed || command_bindings_changed
            }
            ClientShellKeybindingSource::RemoteLocal => false,
        };
        let endpoint_diagnostic = super::config::endpoint_diagnostic(&snapshot);
        self.config_diagnostic = super::config::merged_config_diagnostic(
            self.local_config_diagnostic.as_deref(),
            endpoint_diagnostic.as_deref(),
        );
        let boot_changed = endpoint_boot_changed
            || self
                .snapshot
                .as_ref()
                .is_some_and(|current| current.boot_id != snapshot.boot_id);
        if boot_changed
            || self
                .pane_surface
                .as_ref()
                .is_none_or(|surface| surface.projection_revision != snapshot.revision)
        {
            self.hits = ShellHitMap::default();
        }
        if boot_changed {
            // A reboot must not turn Enter on a stale preview into focus on a reused ID.
            let preview = (self.mode == ClientShellMode::Navigate)
                .then(|| self.navigate_workspace_id.take())
                .flatten();
            self.reset_endpoint_projection();
            self.navigate_workspace_id = preview;
        }
        if snapshot_keybindings_changed {
            if let Err(err) = self.config.apply_snapshot_keybindings(
                snapshot.server_keybindings_toml.as_deref(),
                &snapshot.commands,
            ) {
                self.set_endpoint_error(err);
            } else if active_keymap_changed
                && (matches!(
                    self.mode,
                    ClientShellMode::Navigate | ClientShellMode::Resize
                ) || (self.mode == ClientShellMode::Prefix
                    // The key after it is for the place the switch leads to (fork issue 727).
                    && !self.switch_under_way()))
            {
                self.mode = ClientShellMode::Terminal;
            }
        }
        let tab_layout_changed = self.snapshot.as_deref().is_none_or(|current| {
            current.tabs.len() != snapshot.tabs.len()
                || current
                    .tabs
                    .iter()
                    .zip(&snapshot.tabs)
                    .any(|(left, right)| {
                        left.tab_id != right.tab_id
                            || left.workspace_id != right.workspace_id
                            || left.label != right.label
                            || left.zoomed != right.zoomed
                    })
                || render::tab_bar_status_width(current) != render::tab_bar_status_width(&snapshot)
        });
        if self
            .snapshot
            .as_deref()
            .and_then(|current| current.focused_workspace_id.as_deref())
            != snapshot.focused_workspace_id.as_deref()
        {
            self.reveal_focused_workspace = true;
            self.config.follow_workspace = true;
        }
        if self
            .snapshot
            .as_deref()
            .and_then(|current| current.focused_pane_id.as_deref())
            != snapshot.focused_pane_id.as_deref()
        {
            self.config.follow_agent = true;
        }
        if tab_layout_changed
            || self
                .snapshot
                .as_deref()
                .and_then(|current| current.focused_tab_id.as_deref())
                != snapshot.focused_tab_id.as_deref()
        {
            self.reveal_focused_tab = true;
        }
        let popup_id = self.popup_terminal_id.as_deref();
        let marked = match &self.word_selection_gesture {
            Some(gesture) => Some(&gesture.pane_id),
            None => self.selection.as_ref().map(|selection| &selection.pane_id),
        };
        let selection_focus_lost = if popup_id.is_some() && marked.map(String::as_str) == popup_id {
            // Over the popup, which no snapshot lists: its end is in the surface.
            false
        } else if let Some(gesture) = self.word_selection_gesture.as_mut() {
            let focused_pane = snapshot.focused_pane_id.as_deref();
            // Remember confirmed focus across intermediate snapshots with no
            // focused pane, without rejecting the gesture's in-flight focus request.
            gesture.focus_confirmed |= focused_pane == Some(gesture.pane_id.as_str());
            !snapshot
                .panes
                .iter()
                .any(|pane| pane.pane_id == gesture.pane_id)
                || (gesture.focus_confirmed
                    && focused_pane.is_some_and(|pane_id| pane_id != gesture.pane_id))
        } else {
            self.selection.as_ref().is_some_and(|selection| {
                snapshot.focused_pane_id.as_deref() != Some(selection.pane_id.as_str())
                    || !snapshot
                        .panes
                        .iter()
                        .any(|pane| pane.pane_id == selection.pane_id)
            })
        };
        if selection_focus_lost {
            self.selection = None;
            self.selection_autoscroll = None;
            self.selection_autoscroll_deadline = None;
            self.selection_highlight_clear_deadline = None;
            self.word_selection_gesture = None;
            self.last_pane_click = None;
        }
        if let Some(copy_pane_id) = self
            .copy_mode
            .as_ref()
            .map(|copy_mode| copy_mode.pane_id.clone())
        {
            let in_popup = self.is_popup(&copy_pane_id);
            let pane_exists = in_popup
                || snapshot
                    .panes
                    .iter()
                    .any(|pane| pane.pane_id == copy_pane_id);
            let pane_focused =
                in_popup || snapshot.focused_pane_id.as_deref() == Some(copy_pane_id.as_str());
            if !pane_exists {
                self.copy_mode = None;
                self.reset_copy_pipeline();
                if self
                    .selection
                    .as_ref()
                    .is_some_and(|selection| selection.pane_id == copy_pane_id)
                {
                    self.selection = None;
                    self.stop_selection_autoscroll();
                    self.selection_highlight_clear_deadline = None;
                }
                if self.mode == ClientShellMode::Copy {
                    self.mode = ClientShellMode::Terminal;
                }
            } else if pane_focused {
                if self.mode == ClientShellMode::Terminal {
                    self.mode = ClientShellMode::Copy;
                }
                if self.selection.is_none() {
                    self.sync_copy_selection();
                }
            } else {
                if self
                    .selection
                    .as_ref()
                    .is_some_and(|selection| selection.pane_id == copy_pane_id)
                {
                    self.selection = None;
                    self.stop_selection_autoscroll();
                    self.selection_highlight_clear_deadline = None;
                }
                if self.mode == ClientShellMode::Copy {
                    self.mode = ClientShellMode::Terminal;
                }
            }
        }
        if self.mode == ClientShellMode::Navigate && self.navigate_workspace_id.is_none() {
            self.navigate_workspace_id = snapshot
                .focused_workspace_id
                .as_deref()
                .and_then(|id| self.navigation_target(&self.active_endpoint_id, id));
            self.reveal_mobile_workspace = self.mobile_layout_active();
        }
        let popup_id = self.popup_terminal_id.as_ref();
        let pane_exists = |pane_id: &String| {
            popup_id == Some(pane_id) || snapshot.panes.iter().any(|pane| &pane.pane_id == pane_id)
        };
        self.pane_scroll_in_flight
            .retain(|pane_id, _| pane_exists(pane_id));
        self.pane_scroll_queued
            .retain(|pane_id, _| pane_exists(pane_id));
        self.pane_scroll_targets
            .retain(|pane_id, _| pane_exists(pane_id));

        if !self.config.startup_onboarding {
            match snapshot.product_announcement.as_ref() {
                Some(announcement) => {
                    let key = (announcement.version.clone(), announcement.id.clone());
                    let already_open = matches!(
                        self.overlay.as_ref(),
                        Some(ClientShellOverlay::ProductAnnouncement(current))
                            if current.version == announcement.version && current.id == announcement.id
                    );
                    let may_open = self.overlay.is_none()
                        || matches!(
                            self.overlay.as_ref(),
                            Some(ClientShellOverlay::ProductAnnouncement(_))
                        );
                    if self.dismissed_product_announcement.as_ref() != Some(&key)
                        && may_open
                        && !already_open
                    {
                        self.overlay = Some(ClientShellOverlay::ProductAnnouncement(
                            product_announcement_state(announcement),
                        ));
                    }
                }
                None if matches!(
                    self.overlay.as_ref(),
                    Some(ClientShellOverlay::ProductAnnouncement(_))
                ) =>
                {
                    self.overlay = None;
                    self.chrome_drag = None;
                    self.dismissed_product_announcement = None;
                }
                None => {
                    self.dismissed_product_announcement = None;
                }
            }
        }
        if let Some(ClientShellOverlay::ReleaseNotes(current)) = self.overlay.as_ref() {
            match snapshot.release_notes.as_ref() {
                Some(notes)
                    if current.version != notes.version
                        || current.body != notes.body
                        || current.preview != notes.preview =>
                {
                    self.overlay =
                        Some(ClientShellOverlay::ReleaseNotes(release_notes_state(notes)));
                    self.chrome_drag = None;
                }
                None => {
                    self.overlay = None;
                    self.chrome_drag = None;
                }
                Some(_) => {}
            }
        }
        self.snapshot = Some(snapshot);
        self.note_shown_space();
        self.note_shown_pane();
        self.reconcile_application_scroll_projection();
        self.reconcile_pending_workspace_highlight();
        self.track_focus_use(std::time::SystemTime::now());
        let pending_surface = self.pending_pane_surface.take();
        if let Some(surface) = pending_surface {
            let matching = self.snapshot.as_ref().is_some_and(|snapshot| {
                surface.boot_id == snapshot.boot_id
                    && surface.projection_revision == snapshot.revision
            });
            if matching {
                self.install_pane_surface(surface, false);
            } else if self.snapshot.as_ref().is_some_and(|snapshot| {
                surface.boot_id == snapshot.boot_id
                    && surface.projection_revision > snapshot.revision
            }) {
                self.pending_pane_surface = Some(surface);
            }
        }
        self.resume_mobile_switcher_if_ready();
        self.reconcile_input_source();
    }

    pub(crate) fn has_presented_surface(&self) -> bool {
        self.pane_surface.is_some()
    }

    pub(crate) fn set_pane_surface(&mut self, surface: PaneSurfaceFrame) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if surface.boot_id != snapshot.boot_id || surface.projection_revision < snapshot.revision {
            return;
        }
        if self.pane_surface.as_ref().is_some_and(|current| {
            self.pane_surface_generation == self.active_snapshot_generation
                && current.boot_id == surface.boot_id
                && (surface.projection_revision < current.projection_revision
                    || (surface.projection_revision == current.projection_revision
                        && surface.surface_revision < current.surface_revision))
        }) {
            return;
        }
        if surface.projection_revision == snapshot.revision.saturating_add(1) {
            // The next expected surface waits separately for its exact snapshot. Keeping the
            // current pair avoids treating this speculative successor as presentation evidence.
            self.pending_pane_surface = Some(surface);
            self.hits = ShellHitMap::default();
            return;
        }
        // A surface that skips one or more revisions supersedes any retained pair, but is still
        // not rendered until its matching snapshot arrives. Retain it monotonically so delayed
        // intermediate surfaces cannot replace it.
        self.install_pane_surface(surface, true);
    }

    fn install_pane_surface(&mut self, mut surface: PaneSurfaceFrame, retain_future: bool) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if surface.boot_id != snapshot.boot_id
            || surface.projection_revision < snapshot.revision
            || (!retain_future && surface.projection_revision != snapshot.revision)
            || self.pane_surface.as_ref().is_some_and(|current| {
                self.pane_surface_generation == self.active_snapshot_generation
                    && current.boot_id == surface.boot_id
                    && (surface.projection_revision < current.projection_revision
                        || (surface.projection_revision == current.projection_revision
                            && surface.surface_revision < current.surface_revision))
            })
        {
            return;
        }
        // A retained future surface is not presentable yet. Clear hit targets immediately; the
        // exact-pair compose guard prevents it from replacing the visible frame.
        if surface.projection_revision != snapshot.revision {
            self.hits = ShellHitMap::default();
        }
        let popup_pane = super::popup_text::take_popup_pane(&mut surface);
        self.acknowledge_active_surface_agents(&surface);
        let previous_popup = self.popup_terminal_id.clone();
        let next_popup = surface
            .popup
            .as_deref()
            .map(|popup| popup.terminal_id.clone());
        if previous_popup != next_popup {
            if next_popup.is_some() && matches!(self.overlay, Some(ClientShellOverlay::Settings(_)))
            {
                self.cancel_settings_overlay();
            }
            if let Some(terminal_id) = previous_popup.as_ref() {
                self.input_leases
                    .suppress_target(&ClientInputTarget::Popup(terminal_id.clone()));
            }
            self.mode = ClientShellMode::Terminal;
            self.navigate_workspace_id = None;
            if !matches!(
                self.overlay.as_ref(),
                Some(ClientShellOverlay::Onboarding | ClientShellOverlay::ProductAnnouncement(_))
            ) {
                self.overlay = self
                    .config
                    .startup_onboarding
                    .then_some(ClientShellOverlay::Onboarding);
            }
            self.selection = None;
            self.last_pane_click = None;
            self.selection_autoscroll = None;
            self.selection_autoscroll_deadline = None;
            self.selection_highlight_clear_deadline = None;
            self.word_selection_gesture = None;
            self.copy_mode = None;
            self.reset_copy_pipeline();
            self.chrome_drag = None;
            self.workspace_press = None;
            self.tab_press = None;
            if self.pane_mouse_gesture.as_ref().is_some_and(|gesture| {
                gesture.hit.popup && previous_popup.as_deref() == Some(gesture.hit.pane_id.as_str())
            }) {
                self.pane_mouse_gesture = None;
            }
            self.hits.popup = None;
            self.endpoint_error = None;
            self.endpoint_error_deadline = None;
            self.popup_pending = false;
            self.popup_pending_deadline = None;
            self.popup_prefix = None;
        }
        let next_pane = |id: &String| {
            let mut panes = surface.panes.iter().chain(&popup_pane);
            panes.find(|pane| &pane.pane_id == id)
        };
        let selection_pane = match &self.word_selection_gesture {
            Some(gesture) => Some(&gesture.pane_id),
            None => self.selection.as_ref().map(|selection| &selection.pane_id),
        };
        let selection_invalidated = selection_pane.is_some_and(|pane_id| {
            let (Some(previous), Some(next)) = (self.text_pane(pane_id), next_pane(pane_id)) else {
                return false;
            };
            previous.inner_rect.width != next.inner_rect.width
                || previous.inner_rect.height != next.inner_rect.height
                || previous.alternate_screen_active != next.alternate_screen_active
                // Ordinary selections are live buffer ranges. Only word gestures
                // cache content-dependent boundaries that output can invalidate.
                || (self.word_selection_gesture.is_some()
                    && previous.content_revision != next.content_revision)
        });
        if selection_invalidated {
            self.word_selection_gesture = None;
            self.selection = None;
            self.stop_selection_autoscroll();
            self.selection_highlight_clear_deadline = None;
        }
        for pane in surface.panes.iter().chain(&popup_pane) {
            let Some(target) = self.pane_scroll_targets.get(&pane.pane_id).copied() else {
                continue;
            };
            let Some(scroll) = pane.scroll else {
                continue;
            };
            let target =
                target.min(usize::try_from(scroll.max_offset_from_bottom).unwrap_or(usize::MAX));
            if usize::try_from(scroll.offset_from_bottom).unwrap_or(usize::MAX) == target {
                self.pane_scroll_targets.remove(&pane.pane_id);
            }
        }
        let mut invalidated_copy_pane = None;
        if let Some(copy_mode) = self.copy_mode.as_mut() {
            if let Some(pane) = next_pane(&copy_mode.pane_id) {
                let geometry = (pane.inner_rect.width, pane.inner_rect.height);
                let coordinates_changed = copy_mode.geometry != geometry
                    || copy_mode.alternate_screen_active != pane.alternate_screen_active;
                if copy_mode.content_revision != pane.content_revision || coordinates_changed {
                    copy_mode.content_revision = pane.content_revision;
                    copy_mode.geometry = geometry;
                    copy_mode.alternate_screen_active = pane.alternate_screen_active;
                    if coordinates_changed {
                        copy_mode.selection = None;
                        invalidated_copy_pane = Some(copy_mode.pane_id.clone());
                    }
                    copy_mode.search_matches.clear();
                    copy_mode.search_total = 0;
                    copy_mode.search_current = None;
                    copy_mode.search_current_global = None;
                    copy_mode.search_generation = copy_mode.search_generation.saturating_add(1);
                    copy_mode.copy_after_search = false;
                }
                if let Some(scroll) = pane.scroll {
                    let actual_offset =
                        usize::try_from(scroll.offset_from_bottom).unwrap_or(usize::MAX);
                    if !self.pane_scroll_targets.contains_key(&pane.pane_id) {
                        copy_mode.offset_from_bottom = actual_offset;
                    }
                    copy_mode.max_offset_from_bottom =
                        usize::try_from(scroll.max_offset_from_bottom).unwrap_or(usize::MAX);
                }
            }
        }
        if invalidated_copy_pane.as_ref().is_some_and(|pane_id| {
            self.selection
                .as_ref()
                .is_some_and(|selection| &selection.pane_id == pane_id)
        }) {
            self.selection = None;
            self.stop_selection_autoscroll();
            self.selection_highlight_clear_deadline = None;
        }
        self.popup_terminal_id = next_popup;
        self.popup_pane = popup_pane;
        self.graphics
            .set_scene(std::mem::take(&mut surface.graphics));
        self.end_pane_note();
        self.pane_surface = Some(surface);
        self.pane_surface_generation = self.active_snapshot_generation;
        self.reconcile_application_scroll_projection();
        self.invalidate_link_hover();
        self.resume_mobile_switcher_if_ready();
        self.reconcile_input_source();
    }

    pub(crate) fn tick_popup_pending(&mut self, now: std::time::Instant) {
        if self
            .popup_pending_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.popup_pending = false;
            self.popup_pending_deadline = None;
        }
    }

    #[cfg(test)]
    pub(crate) fn show_copy_feedback(&mut self, now: std::time::Instant) -> bool {
        self.show_copy_feedback_for(None, None, now)
    }

    pub(crate) fn tick_copy_feedback(&mut self, now: std::time::Instant) -> bool {
        let mut repaint = false;
        if self
            .copy_feedback_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.copy_feedback = None;
            self.copy_feedback_deadline = None;
            repaint = true;
        }
        if self
            .selection_highlight_clear_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.selection = None;
            self.selection_highlight_clear_deadline = None;
            repaint = true;
        }
        repaint
    }

    /// Show a transient client-side action error, restarting its lifetime.
    ///
    /// Every assignment must go through this setter so a repeated identical
    /// message gets a fresh deadline instead of inheriting the previous one.
    pub(super) fn set_endpoint_error(&mut self, message: impl Into<String>) {
        self.endpoint_error = Some(message.into());
        self.endpoint_error_deadline = Some(
            std::time::Instant::now() + std::time::Duration::from_secs(ENDPOINT_ERROR_TIMEOUT_SECS),
        );
    }

    pub(crate) fn tick_endpoint_error(&mut self, now: std::time::Instant) -> bool {
        if self.endpoint_error.is_none() {
            self.endpoint_error_deadline = None;
            return false;
        }
        if self
            .endpoint_error_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.endpoint_error = None;
            self.endpoint_error_deadline = None;
            return true;
        }
        false
    }

    pub(crate) fn timer_delay(&self, now: std::time::Instant) -> std::time::Duration {
        let default = std::time::Duration::from_millis(100);
        self.selection_autoscroll_deadline
            .into_iter()
            .chain(self.wheel_glide_deadline)
            .chain(self.selection_repaint_deadline)
            .chain(self.activity_deadline)
            .chain(self.ghost_deadline)
            .chain(self.config.sort_motion.deadline)
            .chain(self.pane_labels_until)
            .chain(self.repeat_until)
            .chain(self.zero_peek_deadline())
            .min()
            .map(|deadline| deadline.saturating_duration_since(now).min(default))
            .unwrap_or(default)
    }

    pub(crate) fn invalidate_pane_surface(&mut self) {
        self.pane_surface = None;
        self.pending_pane_surface = None;
        self.hits = ShellHitMap::default();
        self.host_mouse_pixels = None;
    }
}
