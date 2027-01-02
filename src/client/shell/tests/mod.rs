use super::*;
use crate::api::schema::AgentStatus;
use crate::protocol::{
    ClientShellAgent, ClientShellPane, ClientShellTab, ClientShellWorktree, PaneSurfacePane,
    PaneSurfaceSplit, PaneSurfaceSplitDirection, SurfaceRect,
};
use crossterm::event::MouseEvent;
mod port_clear_scrollback;
mod port_input;
mod port_layout;
mod port_layout_cycle;
mod port_navigate;
mod port_scroll;
mod port_sync;
mod text_editing;
mod todays_window;

pub(super) fn snapshot() -> ClientShellSnapshot {
    ClientShellSnapshot {
        resource_facts: None,
        view_binding: None,
        popup_command_id: None,
        agent_repositories: Default::default(),
        boot_id: "boot-1".into(),
        revision: 1,
        config_diagnostic: None,
        product_announcement: None,
        update_available: None,
        update_install_command: "herdr update".into(),
        server_keybindings_toml: None,
        latest_release_notes_available: false,
        integration_updates_available: false,
        worktree_directory: "/tmp/herdr-worktrees".into(),
        release_notes: None,
        focused_workspace_id: Some("ws_1".into()),
        focused_tab_id: Some("tab_1".into()),
        focused_pane_id: Some("pane_1".into()),
        tab_bar_right: Vec::new(),
        tab_bar_right_separator: " ".into(),
        agent_view_label: None,
        agent_order: Vec::new(),
        workspaces: vec![ClientShellWorkspace {
            workspace_id: "ws_1".into(),
            active_tab_id: "tab_1".into(),
            new_workspace_cwd: "/repo".into(),
            number: 1,
            label: "client-shell".into(),
            custom_label: false,
            branch: Some("main".into()),
            git_ahead_behind: None,
            tokens: Vec::new(),
            worktree: None,
            focused: true,
            agent_status: AgentStatus::Idle,
        }],
        tabs: vec![ClientShellTab {
            tab_id: "tab_1".into(),
            workspace_id: "ws_1".into(),
            number: 1,
            label: "1".into(),
            custom_label: false,
            zoomed: false,
            focused: true,
            agent_status: AgentStatus::Idle,
        }],
        panes: vec![ClientShellPane {
            pane_id: "pane_1".into(),
            workspace_id: "ws_1".into(),
            tab_id: "tab_1".into(),
            label: None,
            cwd: Some("/repo".into()),
            foreground_cwd: Some("/repo".into()),
            focused: true,
            right_click_passthrough: false,
        }],
        agents: Vec::new(),
        commands: Vec::new(),
    }
}

fn worktree_list_result(open_workspace_id: Option<&str>) -> crate::api::schema::ResponseResult {
    crate::api::schema::ResponseResult::WorktreeList {
        source: crate::api::schema::WorktreeSourceInfo {
            repo_key: "repo-key".into(),
            repo_name: "repo".into(),
            repo_root: "/repo".into(),
            source_checkout_path: "/repo".into(),
            source_workspace_id: Some("ws_1".into()),
        },
        worktrees: vec![crate::api::schema::WorktreeInfo {
            path: "/repo-feature".into(),
            branch: Some("feature".into()),
            is_bare: false,
            is_detached: false,
            is_prunable: false,
            is_linked_worktree: true,
            open_workspace_id: open_workspace_id.map(str::to_owned),
            label: "repo".into(),
        }],
    }
}

pub(super) fn surface() -> PaneSurfaceFrame {
    let surface_buffer = Buffer::with_lines(["LIVE", "PANE"]);
    PaneSurfaceFrame {
        boot_id: "boot-1".into(),
        projection_revision: 1,
        surface_revision: 1,
        frame: FrameData::from_ratatui_buffer_with_hyperlinks(
            &surface_buffer,
            Some(crate::protocol::CursorState {
                x: 1,
                y: 1,
                visible: true,
                shape: 2,
            }),
            &[],
        ),
        panes: vec![PaneSurfacePane {
            pane_id: "pane_1".into(),
            content_revision: 0,
            rect: SurfaceRect {
                x: 0,
                y: 0,
                width: 4,
                height: 2,
            },
            inner_rect: SurfaceRect {
                x: 0,
                y: 0,
                width: 4,
                height: 2,
            },
            scrollbar_rect: None,
            scroll: None,
            focused: true,
            mouse_reporting: false,
            sgr_pixel_mouse: false,
            alternate_screen_active: false,
            pixel_width: 0,
            pixel_height: 0,
        }],
        splits: Vec::new(),
        popup: None,
        graphics: crate::protocol::SurfaceGraphicsScene::default(),
    }
}

fn frame_rows(frame: &FrameData) -> Vec<String> {
    frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol.as_str()).collect())
        .collect()
}

/// Absolute cell position of `needle` inside `area`, for style assertions.
fn cell_symbol_position(frame: &FrameData, area: Rect, needle: &str) -> (u16, u16) {
    let rows = frame_rows(frame);
    for y in area.y..area.bottom().min(frame.height) {
        let row = &rows[y as usize];
        let slice = row
            .chars()
            .skip(area.x as usize)
            .take(area.width as usize)
            .collect::<String>();
        if let Some(byte) = slice.find(needle) {
            let column = slice[..byte].chars().count() as u16 + area.x;
            return (column, y);
        }
    }
    let visible = (area.y..area.bottom().min(frame.height))
        .map(|y| {
            rows[y as usize]
                .chars()
                .skip(area.x as usize)
                .take(area.width as usize)
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    panic!("symbol {needle:?} not found in {area:?}: {visible:?}");
}

fn pane_scroll_result(
    offset_from_bottom: u64,
    max_offset_from_bottom: u64,
    viewport_rows: u64,
) -> crate::api::schema::ResponseResult {
    crate::api::schema::ResponseResult::PaneInfo {
        pane: crate::api::schema::PaneInfo {
            pane_id: "pane_1".into(),
            terminal_id: "terminal_1".into(),
            workspace_id: "ws_1".into(),
            tab_id: "tab_1".into(),
            focused: true,
            cwd: None,
            foreground_cwd: None,
            restore_error: None,
            suspended: false,
            core_waiting: false,
            core_unreachable_since: None,
            core_waiting_cause: None,
            machine: None,
            core_address: None,
            core_session: None,
            machine_address: None,
            machine_core_session: None,
            suspend_cause: None,
            label: None,
            agent: None,
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            display_agent: None,
            agent_status: crate::api::schema::AgentStatus::Unknown,
            pinned: false,
            synced: false,
            blocked_reason: None,
            blocked_since: None,
            state_labels: HashMap::new(),
            tokens: HashMap::new(),
            agent_session: None,
            last_input_at_unix: None,
            last_human_input_at_unix: None,
            pane_key: None,
            run_id: None,
            scroll: Some(crate::api::schema::PaneScrollInfo {
                offset_from_bottom,
                max_offset_from_bottom,
                viewport_rows,
                alternate_screen: false,
            }),
            revision: 0,
        },
    }
}

fn copy_search_result(
    matches: Vec<crate::api::schema::PaneTextRange>,
    current: Option<u32>,
) -> crate::api::schema::ResponseResult {
    let total = matches.len() as u64;
    crate::api::schema::ResponseResult::PaneCopySearch {
        pane_id: "pane_1".into(),
        content_revision: 0,
        matches,
        total,
        current,
        current_global: current.map(u64::from),
    }
}

fn surface_with_popup() -> PaneSurfaceFrame {
    let mut surface = surface();
    let popup_buffer = Buffer::with_lines(["popup-live", "", ""]);
    surface.popup = Some(Box::new(crate::protocol::ClientShellPopupSurface {
        terminal_id: "terminal-popup".into(),
        title: "popup title".into(),
        width: Some(crate::protocol::ClientShellPopupSize::Cells(12)),
        height: Some(crate::protocol::ClientShellPopupSize::Cells(5)),
        frame: FrameData::from_ratatui_buffer_with_hyperlinks(
            &popup_buffer,
            Some(crate::protocol::CursorState {
                x: 2,
                y: 1,
                visible: true,
                shape: 1,
            }),
            &[],
        ),
        mouse_reporting: true,
        sgr_pixel_mouse: false,
        pixel_width: 0,
        pixel_height: 0,
    }));
    surface
}

mod activity_step;
mod add_machine;
mod agents_worktrees_notifications;
pub(super) mod background_order;
mod chrome_context;
mod close_pane;
mod close_tab;
mod coin_bar;
mod color_bars;
mod color_top_bar;
mod copy;
#[cfg(unix)]
mod core_machine_split;
mod endpoint_requests;
mod endpoints;
mod force_confirm;
mod fork_modals;
mod ghosts;
mod graphics;
mod idle_fold;
mod indicator_clicks;
mod info_resize;
mod input_conformance;
#[path = "input.rs"]
mod input_domain;
mod keybindings_settings;
mod last_pane;
mod link_hover;
mod list_cost;
mod mark_read;
mod merged_spaces;
mod mobile;
mod mouse_selection;
mod move_picker;
mod navigator_overlays;
mod note_chip;
mod notification_center;
mod other_machine;
mod palette;
mod pane_note;
mod pane_scrollbar;
mod popup_focus_projection;
mod popup_text;
#[cfg(unix)]
mod quiet_reconnect;
mod remembered;
mod search_ranking;
mod sidebar_search;
mod space_appearance;
mod startup_overlays;
mod stopped;
mod superspace_groups;
mod superspace_keys;
mod superspace_looks;
mod superspace_machine_name;
mod superspaces;
mod switch_hold;
mod switch_to_machine;
mod tab_bar_stats;
mod todo_board;
mod todo_overlays;
mod tui_look;
mod turning_moon;
mod wheel_glide;
mod work_panel;
mod zero_peek;

#[test]
fn resize_summary_survives_composition_with_connected_version() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_endpoint_server_version(&ClientEndpointId::Local, Some("connected-build".into()));
    let layout = state.layout(180, 30);
    let mut surface = surface();
    let area = Rect::new(0, 0, layout.pane_surface.width, layout.pane_surface.height);
    surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
    surface.panes[0].rect.width = area.width;
    surface.panes[0].rect.height = area.height;
    surface.panes[0].inner_rect = surface.panes[0].rect;
    state.set_pane_surface(surface);
    state.mode = ClientShellMode::Resize;
    let frame = state.compose(180, 30).unwrap();
    let text = frame_rows(&frame).join("\n");
    assert!(text.contains(" RESIZE   window  180x30 "), "{text}");
    // A dim `version` label, then the version as a green chip (fork issues 174, 264).
    assert!(
        text.contains(
            "  version  connected-build     h/l width  j/k height  1 focus  i info  esc done"
        ),
        "the hints come after the version (fork issue 268): {text}"
    );
    assert!(!text.contains("VERSION"), "{text}");
    // RESIZE keeps its own colour for everything it paints: the chip, the keys and the size badges.
    let violet = crate::protocol::color_to_u32(state.config.palette.resize_violet());
    let (x, y) = cell_symbol_position(&frame, Rect::new(0, 0, 180, 30), "h/l width");
    assert_eq!(
        frame.cells[usize::from(y) * 180 + usize::from(x)].fg,
        violet
    );
    let (x, y) = cell_symbol_position(&frame, Rect::new(0, 0, 180, 30), " RESIZE ");
    assert_eq!(
        frame.cells[usize::from(y) * 180 + usize::from(x)].bg,
        violet
    );
    let (spaces, _) =
        crate::ui::expanded_sidebar_sections(layout.sidebar, state.sidebar_section_split);
    assert!(spaces.height > 0, "the test layout shows the sidebar");
    let badge =
        &frame.cells[usize::from(spaces.bottom() - 1) * 180 + usize::from(spaces.right() - 2)];
    assert_eq!(badge.bg, violet, "sidebar size badge in RESIZE");
}

#[test]
fn display_panes_digits_follow_server_layout_order_and_key_releases_keep_labels_open() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let mut snapshot = snapshot();
    let pane = snapshot.panes[0].clone();
    snapshot.panes = (1..=9)
        .map(|index| ClientShellPane {
            pane_id: format!("pane_{index}"),
            focused: index == 1,
            ..pane.clone()
        })
        .collect();
    state.set_snapshot(Box::new(snapshot));
    let mut surface = surface();
    let pane = surface.panes[0].clone();
    surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(
        &Buffer::empty(Rect::new(0, 0, 60, 20)),
        None,
        &[],
    );
    surface.panes = (1..=9)
        .rev()
        .map(|index| {
            let rect = SurfaceRect {
                x: (index - 1) * 6,
                y: 0,
                width: 6,
                height: 20,
            };
            PaneSurfacePane {
                pane_id: format!("pane_{index}"),
                rect,
                inner_rect: rect,
                focused: index == 1,
                ..pane.clone()
            }
        })
        .collect();
    state.set_pane_surface(surface);
    state.compose(140, 30).unwrap();
    for (digit, expected) in ('1'..='9').zip((1..=9).rev()) {
        state.arm_pane_labels(true, std::time::Instant::now());
        let release = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(KeyCode::Char('i'), KeyModifiers::NONE)
                .with_kind(crossterm::event::KeyEventKind::Release),
        )]);
        assert!(
            state.pane_labels_explicit,
            "prefix+i release must not close its view"
        );
        assert!(release.actions.is_empty() && release.requests.is_empty());
        let press = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(KeyCode::Char(digit), KeyModifiers::NONE),
        )]);
        assert!(!state.pane_labels_explicit);
        assert!(
            matches!(&press.actions[..], [ClientShellAction::Endpoint { request, .. }] if matches!(&request.method, crate::api::schema::Method::PaneFocus(target) if target.pane_id == format!("pane_{expected}")))
        );
        let release = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(KeyCode::Char(digit), KeyModifiers::NONE)
                .with_kind(crossterm::event::KeyEventKind::Release),
        )]);
        assert!(
            release.actions.is_empty() && release.requests.is_empty(),
            "consumed digit release never reaches the PTY"
        );
    }
}
