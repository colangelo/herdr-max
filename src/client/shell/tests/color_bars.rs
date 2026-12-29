//! The sidebar's section headers, edge rows and buttons under
//! `ui.bar_style = "color"` (fork issue 543).

use super::background_order::{machine, two_machines};
use super::*;
use crate::config::{
    AgentPanelSortConfig, BackgroundMarkConfig, BarStyleConfig, SidebarStyleConfig,
    SpacesGroupingConfig, StatusIndicatorStyle,
};
use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};

const MENU: &str = "\u{f035c}  menu";

/// The state of a client with the colour bars, `×◐·□✓` as its state glyphs.
fn color_config() -> Config {
    let mut config = Config::default();
    config.ui.bar_style = BarStyleConfig::Color;
    config.ui.sidebar_style = SidebarStyleConfig::Editorial;
    config.ui.status_indicators = StatusIndicatorStyle::Symbols;
    config.ui.background_mark = BackgroundMarkConfig::Braille;
    config.ui.agent_panel_sort = AgentPanelSortConfig::Priority;
    config.ui.sidebar_min_width = 10;
    config.ui.sidebar_max_width = 90;
    config
}

fn state_with(snapshot: ClientShellSnapshot) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&color_config()));
    set_finished(&mut state, snapshot);
    state
}

/// Sends `snapshot` so that its `Done` agents stay done: a client shows an
/// agent as done only when it saw it work before.
fn set_finished(state: &mut ClientShellState, mut snapshot: ClientShellSnapshot) {
    let mut before = snapshot.clone();
    for agent in &mut before.agents {
        if agent.agent_status == AgentStatus::Done {
            agent.agent_status = AgentStatus::Working;
            agent.state_change_seq = 0;
        }
    }
    before.revision += 1;
    state.set_snapshot(Box::new(before));
    snapshot.revision += 2;
    let mut surface = surface();
    surface.projection_revision = snapshot.revision;
    state.set_snapshot(Box::new(snapshot));
    state.set_pane_surface(surface);
}

/// Draws the frame with a sidebar whose content is `content` cells wide.
fn draw(state: &mut ClientShellState, content: u16) -> Buffer {
    state.sidebar_width = content + 1;
    state
        .compose(150, 30)
        .and_then(|frame| frame.to_ratatui_buffer())
        .expect("frame")
}

fn text(buffer: &Buffer, rect: Rect) -> String {
    (rect.x..rect.right())
        .map(|x| buffer[(x, rect.y)].symbol())
        .collect()
}

/// The row of `y`, as wide as the sidebar's content.
fn row(buffer: &Buffer, content: u16, y: u16) -> String {
    text(buffer, Rect::new(0, y, content, 1))
}

/// The cell of `symbol` in the row `y` of the sidebar.
fn cell<'a>(buffer: &'a Buffer, y: u16, symbol: &str) -> &'a ratatui::buffer::Cell {
    (0..90)
        .map(|x| &buffer[(x, y)])
        .find(|cell| cell.symbol() == symbol)
        .unwrap_or_else(|| panic!("{symbol} is not in {:?}", row(buffer, 90, y)))
}

fn click(state: &mut ClientShellState, x: u16, y: u16) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: x,
        row: y,
        modifiers: KeyModifiers::empty(),
    })])
}

/// Eight spaces with one agent each. `tail` is idle with work left running,
/// `bare` has no known state.
fn eight() -> ClientShellSnapshot {
    let mut snapshot = machine(
        "boot-1",
        &[
            ("ask", AgentStatus::Blocked, 1),
            ("turn", AgentStatus::Working, 2),
            ("held", AgentStatus::Working, 3),
            ("done", AgentStatus::Done, 4),
            ("done2", AgentStatus::Done, 5),
            ("idle", AgentStatus::Idle, 6),
            ("tail", AgentStatus::Idle, 7),
            ("bare", AgentStatus::Unknown, 8),
        ],
        "held",
    );
    if let Some(facts) = snapshot.resource_facts.as_mut() {
        facts.background_count = Some([("tail".to_owned(), 2)].into_iter().collect());
    }
    snapshot
}

#[test]
fn color_headers_count_rows_by_state() {
    let mut state = state_with(eight());
    let buffer = draw(&mut state, 59);
    let agents_y = state.hits.agent_header.y;
    let blank = |cells: usize| " ".repeat(cells);
    // A space counts by the state it shows, an agent by the slot it ranks in.
    assert_eq!(
        row(&buffer, 59, 0),
        format!(" SPACES (8) {} × 1 ◐ 1 · 1 □ 2 ✓ 2", blank(27))
    );
    assert_eq!(
        row(&buffer, 59, agents_y),
        format!(" AGENTS [8] {} × 1 ◐ 1 · 2 □ 2 ✓ 1 priority", blank(18))
    );

    let p = state.config.palette.clone();
    for (y, name, color) in [(0, "S", p.accent), (agents_y, "A", p.mauve)] {
        let name = cell(&buffer, y, name);
        assert_eq!(name.fg, color);
        assert!(name.modifier.contains(Modifier::BOLD));
        let count = cell(&buffer, y, "8");
        assert_eq!((count.fg, count.modifier), (color, name.modifier));
        assert_eq!(row(&buffer, 59, y + 1), format!(" {}", "⎺".repeat(58)));
        assert_eq!(cell(&buffer, y + 1, "⎺").fg, color);
        for (glyph, status) in [
            ("×", AgentStatus::Blocked),
            ("◐", AgentStatus::Working),
            ("·", AgentStatus::Working),
            ("□", AgentStatus::Done),
        ] {
            assert_eq!(
                cell(&buffer, y, glyph).fg,
                state.config.state_color(status),
                "{glyph}"
            );
        }
        assert_eq!(cell(&buffer, y, "✓").fg, p.overlay0, "idle is dim");
    }

    // The hit areas are the drawn name and the drawn sort label.
    assert_eq!(text(&buffer, state.hits.agent_header), " AGENTS [8]");
    let toggle = state.hits.agent_sort_toggle;
    assert_eq!(text(&buffer, toggle), "priority");
    assert_eq!(buffer[(toggle.x, toggle.y)].fg, p.mauve);
    click(&mut state, toggle.x, toggle.y);
    assert_eq!(state.config.agent_panel_sort, AgentPanelSortConfig::Spaces);
    let buffer = draw(&mut state, 59);
    assert_eq!(text(&buffer, state.hits.agent_sort_toggle), "grouped");
}

#[test]
fn a_narrow_color_header_drops_idle_first_and_keeps_name_and_sort() {
    let mut state = state_with(eight());
    for (content, expected) in [
        (40, " AGENTS [8] × 1 ◐ 1 · 2 □ 2 ✓ 1 priority"),
        (39, " AGENTS [8]    × 1 ◐ 1 · 2 □ 2 priority"),
        (35, " AGENTS [8]    × 1 ◐ 1 · 2 priority"),
        (31, " AGENTS [8]    × 1 ◐ 1 priority"),
        (27, " AGENTS [8]    × 1 priority"),
        (23, " AGENTS [8]    priority"),
        (20, " AGENTS [8] priority"),
        (16, " AGENT… priority"),
    ] {
        let buffer = draw(&mut state, content);
        let header = state.hits.agent_header;
        assert_eq!(row(&buffer, content, header.y), expected);
        assert_eq!(text(&buffer, state.hits.agent_sort_toggle), "priority");
        assert!(header.right() < state.hits.agent_sort_toggle.x);
    }
}

#[test]
fn a_color_header_leaves_the_host_name_out_before_a_count() {
    let mut snapshot = eight();
    if let Some(facts) = snapshot.resource_facts.as_mut() {
        facts.host_label = Some("box".into());
    }
    let mut state = state_with(snapshot);
    let buffer = draw(&mut state, 35);
    assert_eq!(row(&buffer, 35, 0), " SPACES (8) × 1 ◐ 1 · 1 □ 2 ✓ 2 BOX");
    let buffer = draw(&mut state, 34);
    assert_eq!(row(&buffer, 34, 0), " SPACES (8)    × 1 ◐ 1 · 1 □ 2 ✓ 2");
}

#[test]
fn the_color_headers_of_several_machines_count_every_space_row() {
    let mut state = two_machines("blocked, working, background, done, idle");
    let local = machine(
        "boot-1",
        &[
            ("done", AgentStatus::Done, 6),
            ("turn", AgentStatus::Working, 1),
        ],
        "",
    );
    set_finished(&mut state, local);
    state.config.bar_style = BarStyleConfig::Color;
    state.config.sidebar_max_width = 90;
    // Dots for every state here: the colours tell them apart.
    let buffer = draw(&mut state, 40);
    assert_eq!(
        row(&buffer, 40, 0),
        format!(" spaces (3) {} ● 1 ■ 1 ● 1", " ".repeat(16))
    );
    let dot = |x: u16| buffer[(x, 0)].fg;
    assert_eq!(dot(29), state.config.state_color(AgentStatus::Working));
    assert_eq!(dot(37), state.config.state_color(AgentStatus::Done));

    assert_eq!(
        row(&buffer, 40, state.hits.agent_header.y),
        format!(" agents [3] {} ● 1 ■ 1 ● 1 priority", " ".repeat(7))
    );

    state.config.spaces_grouping = SpacesGroupingConfig::PerHost;
    let buffer = draw(&mut state, 40);
    assert_eq!(
        row(&buffer, 40, 0),
        format!(" machines (2) {} ● 1 ■ 1 ● 1", " ".repeat(14))
    );
}

#[test]
fn a_collapsed_group_counts_once_by_the_state_it_shows() {
    let mut snapshot = eight();
    // `done` heads a group with `turn` and `held` in it.
    for (index, linked) in [(3, false), (1, true), (2, true)] {
        snapshot.workspaces[index].worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: linked,
        });
    }
    let mut state = state_with(snapshot);
    state.collapsed_groups.insert("repo".into());
    let buffer = draw(&mut state, 40);
    assert!(
        row(&buffer, 40, 0).ends_with("  × 1 ◐ 1 □ 1 ✓ 2"),
        "{}",
        row(&buffer, 40, 0)
    );
}

/// Thirty spaces, idle but for the first two and the last five.
fn thirty() -> ClientShellSnapshot {
    let names: Vec<String> = (0..30).map(|index| format!("s{index:02}")).collect();
    let agents: Vec<(&str, AgentStatus, u64)> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let status = match index {
                1 | 28 => AgentStatus::Done,
                0 | 25 | 26 => AgentStatus::Working,
                27 | 29 => AgentStatus::Blocked,
                _ => AgentStatus::Idle,
            };
            (name.as_str(), status, 1)
        })
        .collect();
    let mut snapshot = machine("boot-1", &agents, "s26");
    if let Some(facts) = snapshot.resource_facts.as_mut() {
        facts.workspace_sort = Some("manual".into());
    }
    snapshot
}

/// The edge rows of one list, scrolled past its first six rows.
fn edges(state: &mut ClientShellState, content: u16, agents: bool) -> (Buffer, Vec<Rect>) {
    state.config.follow_workspace = false;
    state.config.follow_agent = false;
    draw(state, content);
    state.workspace_scroll = 6;
    state.agent_scroll = 6;
    let buffer = draw(state, content);
    let rects = state
        .hits
        .overflow_edges
        .iter()
        .filter(|(_, list, _, _)| *list == agents)
        .map(|(rect, _, _, _)| *rect)
        .collect();
    (buffer, rects)
}

#[test]
fn color_overflow_rows_count_every_hidden_state() {
    for agents in [false, true] {
        let mut state = state_with(thirty());
        state.config.agent_panel_sort = AgentPanelSortConfig::Spaces;
        let (buffer, rects) = edges(&mut state, 50, agents);
        let shown = if agents {
            state.hits.agents.len()
        } else {
            state.hits.workspaces.len()
        };
        let below = 30 - 6 - shown;
        let counted = if agents {
            super::sidebar_chrome::Counted::Agents
        } else {
            super::sidebar_chrome::Counted::Others
        };
        assert_eq!(
            text(&buffer, rects[0]).trim_end(),
            format!(" ↑ more {}  ◐ 1 □ 1 ✓ 4", counted.label(6)),
            "agents: {agents}"
        );
        assert_eq!(
            text(&buffer, rects[1]).trim_end(),
            format!(
                " ↓ more {}  × 2 ◐ 1 · 1 □ 1 ✓ {}",
                counted.label(below),
                below - 5
            ),
            "agents: {agents}"
        );
        let y = rects[1].y;
        let p = &state.config.palette;
        assert_eq!(cell(&buffer, y, "↓").fg, p.overlay0);
        assert_eq!(cell(&buffer, y, "✓").fg, p.overlay0);
        assert_eq!(
            cell(&buffer, y, "×").fg,
            state.config.state_color(AgentStatus::Blocked)
        );
    }
}

#[test]
fn a_color_overflow_row_keeps_its_pins_and_drops_idle_first() {
    let mut snapshot = thirty();
    if let Some(facts) = snapshot.resource_facts.as_mut() {
        facts.workspace_pins = Some(
            [("space_s00".to_owned(), 1), ("space_s01".to_owned(), 2)]
                .into_iter()
                .collect(),
        );
    }
    let mut state = state_with(snapshot);
    // One cell of the content is the scrollbar's.
    for (content, expected) in [
        (39, " ↑↑ pinned (2) · more (4)  ◐ 1 □ 1 ✓ 4"),
        (36, " ↑↑ pinned (2) · more (4)  ◐ 1 □ 1"),
        (32, " ↑↑ pinned (2) · more (4)  ◐ 1"),
        (28, " ↑↑ pinned (2) · more (4)"),
        (18, " ↑↑ pinned (2) ·…"),
    ] {
        let (buffer, rects) = edges(&mut state, content, false);
        assert_eq!(text(&buffer, rects[0]).trim_end(), expected, "{content}");
    }
}

#[test]
fn color_footer_keeps_its_click_areas() {
    let mut state = state_with(eight());
    let buffer = draw(&mut state, 40);
    let p = state.config.palette.clone();
    let (new, menu) = (state.hits.new_workspace, state.hits.global_launcher);
    assert_eq!(text(&buffer, new), " + new");
    assert_eq!(text(&buffer, menu), MENU);
    assert_eq!(menu.right(), 40);
    assert_eq!(buffer[(new.x + 1, new.y)].fg, p.green);
    assert!(buffer[(new.x + 1, new.y)].modifier.contains(Modifier::BOLD));
    assert_eq!(buffer[(menu.x, menu.y)].fg, p.accent);
    // Its line is on the row that divides the lists, which still drags.
    let line = state.hits.sidebar_section_divider;
    assert_eq!((line.y, line.right()), (new.y + 1, menu.right()));
    assert_eq!(text(&buffer, line), format!(" {}", "⎺".repeat(39)));
    assert_eq!(buffer[(line.x + 1, line.y)].fg, p.green);
    let collapse = state.hits.sidebar_toggle;
    assert_eq!(text(&buffer, collapse), "«");
    assert_eq!(buffer[(collapse.x, collapse.y)].fg, p.accent);

    state.config.prompt_new_workspace_name = false;
    let created = click(&mut state, new.right() - 1, new.y);
    assert!(
        matches!(&created.actions[..], [ClientShellAction::Endpoint { request, .. }]
            if matches!(request.method, crate::api::schema::Method::WorkspaceCreate(_)))
    );
    assert!(click(&mut state, new.right(), new.y).actions.is_empty());
    click(&mut state, menu.x, menu.y);
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::GlobalMenu(_))
    ));
}

#[test]
fn a_color_footer_marks_attention_and_names_the_machine() {
    let mut snapshot = eight();
    snapshot.update_available = Some("9.9.9".into());
    let mut state = state_with(snapshot);
    let buffer = draw(&mut state, 40);
    assert_eq!(
        text(&buffer, state.hits.global_launcher),
        format!("● {MENU}")
    );

    let mut state = two_machines("blocked, working, done, idle");
    state.set_pane_surface(surface());
    state.config.bar_style = BarStyleConfig::Color;
    state.config.sidebar_min_width = 10;
    let buffer = draw(&mut state, 30);
    let new = state.hits.new_workspace;
    assert_eq!(text(&buffer, new), " + new on Local");
    assert_eq!(
        buffer[(new.right() - 1, new.y)].fg,
        state.config.palette.overlay0
    );
    // Too narrow for both: the machine is cut, the menu stays whole.
    let buffer = draw(&mut state, 18);
    assert_eq!(text(&buffer, state.hits.new_workspace), " + new on…");
    assert_eq!(text(&buffer, state.hits.global_launcher), MENU);
    assert!(state.hits.new_workspace.right() < state.hits.global_launcher.x);
}
