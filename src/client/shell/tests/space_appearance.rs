//! A space's icon and colour in the sidebar (fork issue 528): the
//! `space_icon` token in space and agent rows.

use super::*;
use crate::client::shell::space_appearance::{AppearanceFocus, ClientSpaceAppearanceOverlay};
use crate::protocol::{CellData, ClientWorkspaceAppearance};
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::style::Color;

/// A 1-cell Nerd Font icon (nf-oct-terminal).
const TERMINAL: &str = "\u{f489}";
const MAUVE: Color = Color::Rgb(0xcb, 0xa6, 0xf7);
const TEAL: Color = Color::Rgb(0x94, 0xe2, 0xd5);

fn three_spaces() -> ClientShellSnapshot {
    let mut snapshot = snapshot();
    let template = snapshot.workspaces[0].clone();
    snapshot.workspaces = [("ws_a", "alpha"), ("ws_b", "bravo"), ("ws_c", "charlie")]
        .into_iter()
        .enumerate()
        .map(|(index, (id, label))| ClientShellWorkspace {
            workspace_id: id.into(),
            label: label.into(),
            number: index + 1,
            focused: index == 0,
            branch: None,
            ..template.clone()
        })
        .collect();
    snapshot.focused_workspace_id = Some("ws_a".into());
    for tab in &mut snapshot.tabs {
        tab.workspace_id = "ws_a".into();
    }
    for pane in &mut snapshot.panes {
        pane.workspace_id = "ws_a".into();
    }
    snapshot
}

pub(super) fn appearance(
    snapshot: &mut ClientShellSnapshot,
    entries: &[(&str, Option<&str>, Option<&str>)],
) {
    let facts = snapshot.resource_facts.get_or_insert_with(Default::default);
    facts.workspace_appearance = Some(
        entries
            .iter()
            .map(|(id, glyph, color)| {
                (
                    (*id).to_string(),
                    ClientWorkspaceAppearance {
                        glyph: glyph.map(str::to_string),
                        color: color.map(str::to_string),
                    },
                )
            })
            .collect(),
    );
}

pub(super) struct Frame {
    pub(super) cells: Vec<CellData>,
    pub(super) width: u16,
}

impl Frame {
    pub(super) fn cell(&self, x: u16, y: u16) -> &CellData {
        &self.cells[usize::from(y) * usize::from(self.width) + usize::from(x)]
    }

    /// The first cell of `needle` drawn on one row of the sidebar (the
    /// default 26 columns), searched cell by cell.
    pub(super) fn find(&self, needle: &str) -> (u16, u16) {
        self.find_within(needle, 26)
    }

    pub(super) fn find_anywhere(&self, needle: &str) -> (u16, u16) {
        self.find_within(needle, usize::from(self.width))
    }

    fn find_within(&self, needle: &str, columns: usize) -> (u16, u16) {
        let symbols: Vec<String> = needle.chars().map(String::from).collect();
        for (y, row) in self.cells.chunks(usize::from(self.width)).enumerate() {
            let row = &row[..row.len().min(columns)];
            for x in 0..row.len() {
                if row[x..]
                    .iter()
                    .zip(&symbols)
                    .filter(|(cell, symbol)| &cell.symbol == *symbol)
                    .count()
                    == symbols.len()
                {
                    return (x as u16, y as u16);
                }
            }
        }
        panic!("{needle:?} is not drawn");
    }
}

pub(super) fn compose(state: &mut ClientShellState) -> Frame {
    let frame = state.compose(100, 30).expect("frame");
    Frame {
        cells: frame.cells.clone(),
        width: frame.width,
    }
}

fn state_with(snapshot: ClientShellSnapshot, config: &Config) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
    state.set_snapshot(Box::new(snapshot));
    state.set_pane_surface(surface());
    state
}

fn fg(color: Color) -> u32 {
    crate::protocol::color_to_u32(color)
}

#[test]
fn space_icon_draws_in_its_colour_and_names_align() {
    let plain = compose(&mut state_with(three_spaces(), &Config::default()));
    let mut styled = three_spaces();
    appearance(
        &mut styled,
        &[
            ("ws_a", Some(TERMINAL), Some("mauve")),
            ("ws_b", Some("🚀"), None),
        ],
    );
    let mut state = state_with(styled, &Config::default());
    let frame = compose(&mut state);

    let names = ["alpha", "bravo", "charlie"].map(|name| (name, frame.find(name)));
    let column = names[0].1 .0;
    for (name, (x, _)) in names {
        assert_eq!(x, column, "{name} starts in the names' column");
    }
    let (_, ya) = names[0].1;
    let (_, yb) = names[1].1;
    let (_, yc) = names[2].1;
    let slot = column - 3;

    // A: the icon cell in mauve, a padding space, then the separator.
    assert_eq!(frame.cell(slot, ya).symbol, TERMINAL);
    assert_eq!(frame.cell(slot, ya).fg, fg(MAUVE));
    assert_eq!(frame.cell(slot + 1, ya).symbol, " ");
    // B: the 2-cell emoji fills the slot, in the name's colour.
    assert_eq!(frame.cell(slot, yb).symbol, "🚀");
    assert_eq!(frame.cell(slot, yb).fg, frame.cell(column, yb).fg);
    // C: a dim dot, not bold as an icon would be, then the padding space.
    assert_eq!(frame.cell(slot, yc).symbol, "·");
    assert_eq!(frame.cell(slot, yc).fg, fg(state.config.palette.overlay0));
    assert_eq!(frame.cell(slot, yc).modifier, 0);
    assert_eq!(frame.cell(slot + 1, yc).symbol, " ");
    // No space has an appearance: no dot anywhere in the sidebar.
    assert!(!plain
        .cells
        .chunks(usize::from(plain.width))
        .any(|row| row[..26].iter().any(|cell| cell.symbol == "·")));

    // Every name keeps the style it has without icons.
    for (name, (x, y)) in names {
        let (plain_x, plain_y) = plain.find(name);
        let (now, before) = (frame.cell(x, y), plain.cell(plain_x, plain_y));
        assert_eq!(
            (now.fg, now.modifier),
            (before.fg, before.modifier),
            "{name}"
        );
        assert_eq!(plain_x + 3, x, "{name} moves right by the slot and a space");
    }
}

/// Fork issue 536: `fg = "space"` draws a name in its space's colour, in both
/// lists, and leaves the name of a space without a colour as it was.
#[test]
fn a_name_styled_with_the_space_colour_takes_it() {
    let config = |style: &str| -> Config {
        toml::from_str(&format!(
            r#"
[ui.sidebar.spaces]
rows = [["state_icon", "space_icon", {{ token = "workspace"{style} }}]]
"#
        ))
        .expect("config")
    };
    let mut styled = three_spaces();
    appearance(
        &mut styled,
        &[
            ("ws_a", Some(TERMINAL), Some("mauve")),
            ("ws_b", Some("🚀"), None),
        ],
    );
    let usual = compose(&mut state_with(styled.clone(), &config("")));
    let frame = compose(&mut state_with(
        styled,
        &config(r#", fg = "space", italic = true"#),
    ));
    let (x, y) = frame.find("alpha");
    assert_eq!(frame.cell(x, y).fg, fg(MAUVE));
    assert_ne!(usual.cell(x, y).fg, fg(MAUVE));
    for name in ["bravo", "charlie"] {
        let (x, y) = frame.find(name);
        assert_eq!(frame.cell(x, y).fg, usual.cell(x, y).fg, "{name}");
        assert_ne!(frame.cell(x, y).modifier, usual.cell(x, y).modifier);
    }
}

#[test]
fn colour_only_and_unknown_names_draw_a_dot() {
    let mut styled = three_spaces();
    appearance(
        &mut styled,
        &[
            ("ws_a", None, Some("teal")),
            ("ws_b", None, Some("a-colour-from-a-newer-build")),
        ],
    );
    let frame = compose(&mut state_with(styled, &Config::default()));

    let (ax, ay) = frame.find("alpha");
    assert_eq!(frame.cell(ax - 3, ay).symbol, "●");
    assert_eq!(frame.cell(ax - 3, ay).fg, fg(TEAL));

    let (bx, by) = frame.find("bravo");
    assert_eq!(frame.cell(bx - 3, by).symbol, "●");
    assert_eq!(
        frame.cell(bx - 3, by).fg,
        frame.cell(bx, by).fg,
        "an unknown name draws in the name colour"
    );
}

/// `fg` and the text styles on the token are for an icon without a colour.
#[test]
fn a_styled_space_icon_token_leaves_the_empty_slot_dim() {
    let mut styled = three_spaces();
    appearance(&mut styled, &[("ws_b", Some(TERMINAL), None)]);
    let config: Config = toml::from_str(
        r##"
[ui.sidebar.spaces]
rows = [["state_icon", { token = "space_icon", fg = "#010203", italic = true }, "workspace"]]
"##,
    )
    .expect("config");
    let mut state = state_with(styled, &config);
    let frame = compose(&mut state);

    let (bx, by) = frame.find("bravo");
    assert_eq!(frame.cell(bx - 3, by).fg, fg(Color::Rgb(1, 2, 3)));
    let (cx, cy) = frame.find("charlie");
    assert_eq!(frame.cell(cx - 3, cy).symbol, "·");
    assert_eq!(frame.cell(cx - 3, cy).fg, fg(state.config.palette.overlay0));
    assert_eq!(frame.cell(cx - 3, cy).modifier, 0);
}

#[test]
fn agent_row_shows_its_space_icon() {
    let mut config = Config::default();
    config.ui.sidebar.agents.rows = vec![vec![
        crate::config::AgentSidebarToken::StateIcon,
        crate::config::AgentSidebarToken::SpaceIcon,
        crate::config::AgentSidebarToken::Agent,
    ]];
    let mut snapshot = three_spaces();
    appearance(&mut snapshot, &[("ws_a", Some(TERMINAL), Some("mauve"))]);
    snapshot.agents = vec![ClientShellAgent {
        pane_id: "pane_1".into(),
        workspace_id: "ws_a".into(),
        tab_id: "tab_1".into(),
        name: None,
        display_agent: Some("agent-x".into()),
        agent: Some("pi".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: AgentStatus::Idle,
        state_change_seq: 1,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: false,
    }];
    let frame = compose(&mut state_with(snapshot, &config));

    let (x, y) = frame.find("agent-x");
    assert_eq!(frame.cell(x - 3, y).symbol, TERMINAL);
    assert_eq!(frame.cell(x - 3, y).fg, fg(MAUVE));
}

// ---- the picker (V20, V21)

fn press(state: &mut ClientShellState, code: KeyCode) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        code,
        KeyModifiers::NONE,
    ))])
}

fn click_at(state: &mut ClientShellState, rect: Rect) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })])
}

fn sent(outcome: &ClientShellInput) -> Vec<crate::api::schema::WorkspaceSetAppearanceParams> {
    outcome
        .actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => match &request.method {
                crate::api::schema::Method::WorkspaceSetAppearance(params) => Some(params.clone()),
                other => panic!("unexpected request {other:?}"),
            },
            _ => None,
        })
        .collect()
}

/// A picker open on `alpha`, whose server advertises the method.
fn picker_state(glyph: Option<&str>, color: Option<&str>) -> ClientShellState {
    let mut snapshot = three_spaces();
    if glyph.is_some() || color.is_some() {
        appearance(&mut snapshot, &[("ws_a", glyph, color)]);
    }
    let mut state = state_with(snapshot, &Config::default());
    state.set_endpoint_methods(Some(vec!["workspace.set_appearance".into()]));
    state.open_space_appearance("ws_a");
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::SpaceAppearance(_))
    ));
    state
}

fn rows_of(frame: &Frame) -> Vec<String> {
    frame
        .cells
        .chunks(usize::from(frame.width))
        .map(|row| row.iter().map(|cell| cell.symbol.as_str()).collect())
        .collect()
}

fn picker(state: &ClientShellState) -> &ClientSpaceAppearanceOverlay {
    match state.overlay.as_ref() {
        Some(ClientShellOverlay::SpaceAppearance(picker)) => picker,
        _ => panic!("the picker is not open"),
    }
}

/// Where the cell under the icon cursor is drawn, when it is in view.
fn cursor_rect(state: &ClientShellState) -> Option<Rect> {
    let cell = picker(state).cell?;
    state
        .hits
        .appearance_glyphs
        .iter()
        .find(|(_, index)| *index == cell)
        .map(|(rect, _)| *rect)
}

fn compose_at(state: &mut ClientShellState, width: u16, height: u16) -> Frame {
    let composed = state.compose(width, height).expect("frame");
    Frame {
        cells: composed.cells.clone(),
        width: composed.width,
    }
}

fn mouse_at(state: &mut ClientShellState, kind: MouseEventKind, column: u16, row: u16) {
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    })]);
}

/// Every cell in view is drawn where it is clickable, inside the popup's
/// grid area.
fn assert_cells_match_the_hits(state: &ClientShellState, frame: &Frame) {
    let cells = picker(state).cells();
    let popup = state.hits.appearance_popup;
    assert!(!state.hits.appearance_glyphs.is_empty());
    for (rect, index) in &state.hits.appearance_glyphs {
        assert_eq!(
            frame.cell(rect.x + 1, rect.y).symbol,
            cells[*index].glyph,
            "{}",
            cells[*index].name
        );
        assert!((popup.y + 9..popup.bottom() - 4).contains(&rect.y));
    }
}

#[test]
fn the_glyph_grid_scrolls_and_follows_the_cursor() {
    // Down through every row, then up into the swatches: the cursor's cell
    // is always drawn under the accent.
    let mut state = picker_state(None, None);
    compose_at(&mut state, 60, 20);
    assert_eq!(state.hits.appearance_popup.height, 18);
    let last = picker(&state).cells().len() - 1;
    let accent = fg(state.config.palette.accent);
    let step = |state: &mut ClientShellState, code: KeyCode| {
        press(state, code);
        let frame = compose_at(state, 60, 20);
        assert_cells_match_the_hits(state, &frame);
        let rect = cursor_rect(state).expect("the cursor stays in view");
        if picker(state).focus == AppearanceFocus::Glyphs {
            assert_eq!(frame.cell(rect.x, rect.y).bg, accent);
        }
    };
    let mut downs = 0;
    loop {
        let before = picker(&state).cell;
        step(&mut state, KeyCode::Down);
        if picker(&state).cell == before {
            break;
        }
        downs += 1;
    }
    let bottom = picker(&state).cell.expect("cell");
    assert!(downs > 6 && last - bottom < 12, "{downs} rows, {bottom}");
    for _ in 1..downs {
        step(&mut state, KeyCode::Up);
    }
    assert_eq!(picker(&state).cell, Some(0));
    assert_eq!(state.hits.appearance_grid.scroll, 0, "with the first name");
    step(&mut state, KeyCode::Up);
    assert_eq!(picker(&state).focus, AppearanceFocus::Colors);
    assert_eq!(picker(&state).swatch, Some(0));

    // The wheel brings later rows into view and a click picks what is drawn.
    let mut state = picker_state(None, None);
    compose_at(&mut state, 60, 20);
    let (over, _) = state.hits.appearance_glyphs[0];
    mouse_at(&mut state, MouseEventKind::ScrollUp, over.x, over.y);
    for _ in 0..2 {
        mouse_at(&mut state, MouseEventKind::ScrollDown, over.x, over.y);
        compose_at(&mut state, 60, 20);
    }
    assert_eq!(state.hits.appearance_grid.scroll, 6);
    let frame = compose_at(&mut state, 60, 20);
    assert_cells_match_the_hits(&state, &frame);
    let (rect, _) = state.hits.appearance_glyphs[5];
    let drawn = frame.cell(rect.x + 1, rect.y).symbol.clone();
    click_at(&mut state, rect);
    assert_eq!(picker(&state).glyph.as_deref(), Some(drawn.as_str()));
    compose_at(&mut state, 60, 20);
    assert_eq!(cursor_rect(&state), Some(rect), "the click moves nothing");

    // Wheel events that arrive before the next draw add up.
    let mut state = picker_state(None, None);
    compose_at(&mut state, 60, 20);
    for _ in 0..2 {
        mouse_at(&mut state, MouseEventKind::ScrollDown, over.x, over.y);
    }
    compose_at(&mut state, 60, 20);
    assert_eq!(state.hits.appearance_grid.scroll, 6);

    // The wheel leaves the cursor behind; the next move brings it back.
    for _ in 0..20 {
        mouse_at(&mut state, MouseEventKind::ScrollDown, over.x, over.y);
        compose_at(&mut state, 60, 20);
    }
    let metrics = state.hits.appearance_grid.metrics.expect("metrics");
    assert_eq!(
        state.hits.appearance_grid.scroll,
        metrics.max_offset_from_bottom
    );
    assert_eq!(cursor_rect(&state), None);
    press(&mut state, KeyCode::Right);
    compose_at(&mut state, 60, 20);
    assert!(cursor_rect(&state).is_some());

    // A filter typed while scrolled starts at the top as one flat list.
    for _ in 0..20 {
        mouse_at(&mut state, MouseEventKind::ScrollDown, over.x, over.y);
        compose_at(&mut state, 60, 20);
    }
    press(&mut state, KeyCode::Char('r'));
    let frame = compose_at(&mut state, 60, 20);
    assert_cells_match_the_hits(&state, &frame);
    assert_eq!(state.hits.appearance_grid.scroll, 0);
    let rect = cursor_rect(&state).expect("the first match");
    assert_eq!(rect.y, state.hits.appearance_popup.y + 9);
    assert!(!rows_of(&frame).join("\n").contains("devices"));

    // A resize keeps the cursor in view and changes the columns.
    let mut state = picker_state(Some("\u{f004}"), None);
    for (width, height, columns) in [(60, 20, 12), (48, 20, 9), (100, 60, 12), (60, 20, 12)] {
        let frame = compose_at(&mut state, width, height);
        assert_eq!(state.hits.appearance_grid.columns, columns);
        assert_cells_match_the_hits(&state, &frame);
        let rect = cursor_rect(&state).expect("heart, far down");
        assert_eq!(frame.cell(rect.x + 1, rect.y).symbol, "\u{f004}");
        assert_eq!(frame.cell(rect.x, rect.y).bg, accent);
        if height == 60 {
            assert_eq!(state.hits.appearance_popup.height, 48);
            let shown = state.hits.appearance_glyphs.len();
            assert_eq!(shown, last + 1, "the largest popup shows every glyph");
            assert_eq!(state.hits.appearance_grid.scrollbar, Rect::default());
        }
    }
}

#[test]
fn the_glyph_grid_scrollbar_jumps_and_drags() {
    let mut state = picker_state(None, None);
    compose_at(&mut state, 60, 20);
    let track = state.hits.appearance_grid.scrollbar;
    let max = state.hits.appearance_grid.metrics.expect("metrics");
    let max = max.max_offset_from_bottom;
    let left = MouseButton::Left;

    mouse_at(
        &mut state,
        MouseEventKind::Down(left),
        track.x,
        track.bottom() - 1,
    );
    compose_at(&mut state, 60, 20);
    assert_eq!(state.hits.appearance_grid.scroll, max);

    mouse_at(
        &mut state,
        MouseEventKind::Down(left),
        track.x,
        track.bottom() - 1,
    );
    mouse_at(&mut state, MouseEventKind::Drag(left), track.x, track.y);
    mouse_at(&mut state, MouseEventKind::Up(left), track.x, track.y);
    compose_at(&mut state, 60, 20);
    assert_eq!(state.hits.appearance_grid.scroll, 0);
    assert!(state.chrome_drag.is_none());
    assert_eq!(picker(&state).glyph, None, "nothing was picked");
}

#[test]
fn the_cursor_keeps_its_column_across_short_rows() {
    let mut state = picker_state(None, None);
    compose_at(&mut state, 100, 30);
    // The first cell, then 10 to the right.
    for _ in 0..11 {
        press(&mut state, KeyCode::Right);
    }
    let rect = |state: &mut ClientShellState| {
        compose_at(state, 100, 30);
        cursor_rect(state).expect("in view")
    };
    let start = rect(&mut state);
    // Devices end in a row of 5 cells: the cursor stops on its last one,
    // skips the next group's name and returns to its column.
    press(&mut state, KeyCode::Down);
    assert_eq!(rect(&mut state).x, start.x);
    press(&mut state, KeyCode::Down);
    let short = rect(&mut state);
    assert_eq!(short.x, start.x - 6 * 4);
    press(&mut state, KeyCode::Down);
    let next = rect(&mut state);
    assert_eq!((next.x, next.y), (start.x, short.y + 2));
    // Right from a group's last cell is the next group's first.
    press(&mut state, KeyCode::Up);
    let first = rect(&mut state);
    press(&mut state, KeyCode::Right);
    let second = rect(&mut state);
    assert_eq!(second.y, first.y + 2);
    assert_eq!(second.x, state.hits.appearance_glyphs[0].0.x);
}

#[test]
fn the_colour_cursor_walks_the_three_swatch_rows() {
    let mut state = picker_state(None, Some("peach"));
    press(&mut state, KeyCode::Tab);
    let swatch = |state: &ClientShellState| picker(state).swatch;
    assert_eq!(swatch(&state), Some(2));
    // Down to the strong and the dark colour of that hue, and back up.
    press(&mut state, KeyCode::Down);
    assert_eq!(swatch(&state), Some(13));
    press(&mut state, KeyCode::Down);
    assert_eq!(swatch(&state), Some(24));
    press(&mut state, KeyCode::Up);
    press(&mut state, KeyCode::Up);
    press(&mut state, KeyCode::Up);
    assert_eq!(swatch(&state), Some(2));
    // Right from the end of a row is the start of the next one.
    for _ in 0..10 {
        press(&mut state, KeyCode::Right);
    }
    assert_eq!(swatch(&state), Some(12));
    let mut picked = picker_state(None, Some("peach"));
    press(&mut picked, KeyCode::Tab);
    press(&mut picked, KeyCode::Down);
    assert_eq!(
        sent(&press(&mut picked, KeyCode::Enter))[0]
            .color
            .as_deref(),
        Some("vivid-orange")
    );
    // The last row is one shorter: down from its missing place is its end.
    let mut last = picker_state(None, Some("magenta"));
    press(&mut last, KeyCode::Tab);
    press(&mut last, KeyCode::Down);
    assert_eq!(swatch(&last), Some(32));
    // Down from the last row is the grid. Coming back starts on the draft's colour, so
    // passing through a swatch does not choose it.
    press(&mut state, KeyCode::Down);
    assert_eq!(picker(&state).focus, AppearanceFocus::Colors);
    press(&mut state, KeyCode::Down);
    assert_eq!(picker(&state).focus, AppearanceFocus::Glyphs);
    press(&mut state, KeyCode::Up);
    assert_eq!(picker(&state).focus, AppearanceFocus::Colors);
    assert_eq!(
        sent(&press(&mut state, KeyCode::Enter))[0].color.as_deref(),
        Some("peach")
    );
    // A colour that left the list is on no swatch, and stays until another is picked.
    let mut older = picker_state(None, Some("maroon"));
    press(&mut older, KeyCode::Tab);
    assert_eq!(swatch(&older), None);
    assert_eq!(
        sent(&press(&mut older, KeyCode::Enter))[0].color.as_deref(),
        Some("maroon")
    );
    // A swatch is clickable, and its hex keeps its text.
    let mut state = picker_state(None, Some("#FF4245"));
    compose_at(&mut state, 100, 30);
    let (vivid_red, _) = state.hits.appearance_swatches[12];
    click_at(&mut state, vivid_red);
    assert_eq!(picker(&state).color.as_deref(), Some("#FF4245"));
    let (wine, _) = state.hits.appearance_swatches[32];
    click_at(&mut state, wine);
    assert_eq!(picker(&state).color.as_deref(), Some("wine"));
}

#[test]
fn space_appearance_picker_layout() {
    let mut state = picker_state(Some(TERMINAL), Some("blue"));
    let frame = {
        let composed = state.compose(100, 30).expect("frame");
        Frame {
            cells: composed.cells.clone(),
            width: composed.width,
        }
    };
    let rows = rows_of(&frame);
    let popup = state.hits.appearance_popup;
    let inside = |y: u16| -> String {
        rows[usize::from(y)]
            .chars()
            .skip(usize::from(popup.x))
            .take(usize::from(popup.width))
            .collect()
    };
    let y = popup.y + 1;
    assert!(inside(y).contains("icon & colour"), "{}", inside(y));
    assert!(inside(y)
        .trim_end_matches('│')
        .trim_end()
        .ends_with("alpha"));
    assert!(inside(y + 1).contains("type to filter icons"));
    // The preview row: the icon in blue before the name.
    let preview: String = inside(y + 2);
    assert!(
        preview.contains(TERMINAL) && preview.contains("alpha"),
        "{preview}"
    );
    let icon_x = popup.x
        + preview
            .chars()
            .position(|ch| ch.to_string() == TERMINAL)
            .expect("icon") as u16;
    assert_eq!(
        frame.cell(icon_x, y + 2).fg,
        fg(Color::Rgb(0x89, 0xb4, 0xfa))
    );
    // The swatch rows: none and the light colours, blue (the 8th) underlined,
    // then the strong and the dark ones, each hue under the other.
    assert!(inside(y + 4).contains("none"));
    assert_eq!(inside(y + 4).matches('●').count(), 11);
    assert_eq!(inside(y + 5).matches('●').count(), 11);
    assert_eq!(inside(y + 6).matches('●').count(), 10);
    assert_eq!(state.hits.appearance_swatches.len(), 33);
    let (red, _) = state.hits.appearance_swatches[1];
    let (vivid_red, _) = state.hits.appearance_swatches[12];
    let (brick, _) = state.hits.appearance_swatches[23];
    assert_eq!((vivid_red.x, vivid_red.y), (red.x, y + 5));
    assert_eq!((brick.x, brick.y), (red.x, y + 6));
    assert_eq!(
        frame.cell(vivid_red.x, vivid_red.y).fg,
        fg(Color::Rgb(0xff, 0x42, 0x45))
    );
    let (blue, _) = state.hits.appearance_swatches[8];
    assert_ne!(
        frame.cell(blue.x, blue.y).modifier & ratatui::style::Modifier::UNDERLINED.bits(),
        0
    );
    // The grid: 12 columns under the group names, `terminal` under the cursor.
    let columns: std::collections::BTreeSet<u16> = state
        .hits
        .appearance_glyphs
        .iter()
        .map(|(rect, _)| rect.x)
        .collect();
    assert_eq!(columns.len(), 12);
    for (name, y) in [("devices", y + 8), ("work", y + 12), ("code", y + 16)] {
        assert_eq!(
            inside(y).trim_matches('│').split_whitespace().next(),
            Some(name)
        );
        assert_eq!(
            frame.cell(popup.x + 2, y).fg,
            fg(state.config.palette.overlay0)
        );
    }
    let cursor = cursor_rect(&state).expect("the cursor's cell is in view");
    assert_eq!(cursor.y, y + 17);
    assert_eq!(frame.cell(cursor.x + 1, cursor.y).symbol, TERMINAL);
    assert_eq!(
        frame.cell(cursor.x, cursor.y).bg,
        fg(state.config.palette.accent)
    );
    assert!(inside(popup.bottom() - 4).contains("terminal"));
    // The buttons.
    let buttons = inside(popup.bottom() - 2);
    for label in ["↵ apply", "del clear", "esc cancel"] {
        assert!(buttons.contains(label), "{buttons}");
    }
}

#[test]
fn space_appearance_picker_too_small() {
    let mut state = picker_state(None, None);
    let composed = state.compose(100, 16).expect("frame");
    let frame = Frame {
        cells: composed.cells.clone(),
        width: composed.width,
    };
    let text = rows_of(&frame).join("\n");
    assert!(
        text.contains("widen the popup — icon & colour needs 44×18"),
        "{text}"
    );
    let (x, y) = frame.find_anywhere("widen");
    assert_eq!(frame.cell(x, y).fg, fg(state.config.palette.yellow));
    assert!(state.hits.appearance_glyphs.is_empty());
}

#[test]
fn space_appearance_picker_filter_pick_apply_cancel_clear() {
    // Filter, pick a swatch with the mouse, enter on the remaining cell.
    let mut state = picker_state(None, None);
    for ch in "rock".chars() {
        assert!(sent(&press(&mut state, KeyCode::Char(ch))).is_empty());
    }
    state.compose(100, 30).expect("frame");
    assert_eq!(state.hits.appearance_glyphs.len(), 1, "only rocket is left");
    let (peach, _) = state.hits.appearance_swatches[2];
    assert!(sent(&click_at(&mut state, peach)).is_empty());
    let outcome = press(&mut state, KeyCode::Enter);
    assert_eq!(
        sent(&outcome),
        [crate::api::schema::WorkspaceSetAppearanceParams {
            workspace_id: "ws_a".into(),
            glyph: Some("\u{f14de}".into()),
            color: Some("peach".into()),
            clear: false,
        }]
    );
    assert!(state.overlay.is_none(), "apply closes the picker");

    // Esc after a change sends nothing; delete sends one clear.
    let mut state = picker_state(Some(TERMINAL), Some("mauve"));
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Right);
    press(&mut state, KeyCode::Char(' '));
    assert!(sent(&press(&mut state, KeyCode::Esc)).is_empty());
    assert!(state.overlay.is_none());
    state.open_space_appearance("ws_a");
    let outcome = press(&mut state, KeyCode::Delete);
    assert_eq!(
        sent(&outcome),
        [crate::api::schema::WorkspaceSetAppearanceParams {
            workspace_id: "ws_a".into(),
            glyph: None,
            color: None,
            clear: true,
        }]
    );

    // A filter that is one glyph is offered first as `custom`.
    let mut state = picker_state(None, None);
    state.handle_raw_events(vec![RawInputEvent::Paste("🦀".into())]);
    let Some(ClientShellOverlay::SpaceAppearance(picker)) = state.overlay.as_ref() else {
        panic!("picker");
    };
    assert_eq!(picker.cells()[0].name, "custom");
    assert_eq!(picker.cells()[0].glyph, "🦀");

    // The buttons are clickable: cancel sends nothing, apply sends.
    let mut state = picker_state(Some(TERMINAL), None);
    state.compose(100, 30).expect("frame");
    let cancel = state.hits.overlay_cancel;
    assert!(sent(&click_at(&mut state, cancel)).is_empty());
    assert!(state.overlay.is_none());
    state.open_space_appearance("ws_a");
    state.compose(100, 30).expect("frame");
    let (cell, _) = state.hits.appearance_glyphs[1];
    click_at(&mut state, cell);
    let apply = state.hits.overlay_primary;
    assert_eq!(
        sent(&click_at(&mut state, apply)),
        [crate::api::schema::WorkspaceSetAppearanceParams {
            workspace_id: "ws_a".into(),
            glyph: Some("\u{f01c4}".into()),
            color: Some(String::new()),
            clear: false,
        }]
    );
}

#[test]
fn the_picker_saves_the_draft_to_the_repo() {
    let ctrl_s = |state: &mut ClientShellState| {
        state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('s'),
            KeyModifiers::CONTROL,
        ))])
    };
    // An older server: no button, and the key does nothing.
    let mut state = picker_state(Some(TERMINAL), Some("mauve"));
    state.compose(100, 30).expect("frame");
    assert_eq!(state.hits.appearance_save, Rect::default());
    assert!(ctrl_s(&mut state).actions.is_empty());
    assert!(state.overlay.is_some());

    let open = || {
        let mut state = picker_state(Some(TERMINAL), Some("mauve"));
        state.set_endpoint_methods(Some(vec![
            "workspace.save_appearance".into(),
            "workspace.set_appearance".into(),
        ]));
        state.open_space_appearance("ws_a");
        let frame = compose_at(&mut state, 100, 30);
        (state, frame)
    };
    let (mut by_key, frame) = open();
    assert!(rows_of(&frame).join("\n").contains("^s to repo"));
    let (mut by_mouse, _) = open();
    let button = by_mouse.hits.appearance_save;
    for outcome in [ctrl_s(&mut by_key), click_at(&mut by_mouse, button)] {
        let [ClientShellAction::Endpoint { request, .. }] = outcome.actions.as_slice() else {
            panic!("one request, got {:?}", outcome.actions.len());
        };
        assert_eq!(
            request.method,
            crate::api::schema::Method::WorkspaceSaveAppearance(
                crate::api::schema::WorkspaceSaveAppearanceParams {
                    workspace_id: "ws_a".into(),
                    glyph: Some(TERMINAL.into()),
                    color: Some("mauve".into()),
                }
            )
        );
    }
    assert!(by_key.overlay.is_none() && by_mouse.overlay.is_none());
}

/// CI review on PR 530: Enter keeps a glyph that is not in the grid, and
/// keeps no glyph as no glyph, unless a cell was picked or moved to.
#[test]
fn enter_keeps_a_glyph_the_grid_does_not_hold() {
    let apply = |glyph: Option<&str>, color: Option<&str>| {
        let mut state = picker_state(glyph, color);
        sent(&press(&mut state, KeyCode::Enter))
    };
    assert_eq!(
        apply(Some("🦀"), Some("mauve")),
        [crate::api::schema::WorkspaceSetAppearanceParams {
            workspace_id: "ws_a".into(),
            glyph: Some("🦀".into()),
            color: Some("mauve".into()),
            clear: false,
        }]
    );
    assert_eq!(
        apply(None, Some("teal")),
        [crate::api::schema::WorkspaceSetAppearanceParams {
            workspace_id: "ws_a".into(),
            glyph: Some(String::new()),
            color: Some("teal".into()),
            clear: false,
        }],
        "a colour-only space gains no icon"
    );

    // Moving onto the grid and pressing Enter does pick the cell.
    let mut state = picker_state(Some("🦀"), None);
    press(&mut state, KeyCode::Right);
    assert_eq!(
        sent(&press(&mut state, KeyCode::Enter))[0].glyph.as_deref(),
        Some("\u{f0322}")
    );

    // A filter that was typed and emptied again chose nothing.
    let mut state = picker_state(Some("🦀"), None);
    press(&mut state, KeyCode::Char('x'));
    press(&mut state, KeyCode::Backspace);
    assert_eq!(
        sent(&press(&mut state, KeyCode::Enter))[0].glyph.as_deref(),
        Some("🦀")
    );

    // A key that changes no text keeps the cursor on the cell it reached.
    let mut state = picker_state(None, None);
    press(&mut state, KeyCode::Right);
    let cell = picker(&state).cell;
    assert!(cell.is_some());
    press(&mut state, KeyCode::Backspace);
    press(&mut state, KeyCode::Home);
    assert_eq!(picker(&state).cell, cell);
}

/// CI review on PR 530: Enter on the colour row keeps a hex colour that is
/// not a palette value, and keeps the text of one that is.
#[test]
fn enter_keeps_a_colour_the_palette_does_not_hold() {
    for color in ["#123456", "#CBA6F7"] {
        let mut state = picker_state(Some(TERMINAL), Some(color));
        press(&mut state, KeyCode::Tab);
        assert_eq!(
            sent(&press(&mut state, KeyCode::Enter)),
            [crate::api::schema::WorkspaceSetAppearanceParams {
                workspace_id: "ws_a".into(),
                glyph: Some(TERMINAL.into()),
                color: Some(color.into()),
                clear: false,
            }],
            "{color}"
        );
    }
    // Picking a swatch does change it.
    let mut state = picker_state(Some(TERMINAL), Some("#123456"));
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Right);
    assert_eq!(
        sent(&press(&mut state, KeyCode::Enter))[0].color.as_deref(),
        Some(""),
        "the first move lands on none"
    );
    // Going through the swatches with up and down does not.
    let mut state = picker_state(Some(TERMINAL), Some("#123456"));
    for code in [KeyCode::Tab, KeyCode::Up, KeyCode::Down, KeyCode::Tab] {
        press(&mut state, code);
    }
    assert_eq!(
        sent(&press(&mut state, KeyCode::Enter))[0].color.as_deref(),
        Some("#123456")
    );
}

/// CI review on PR 530 (design D6): the key against a server without the
/// method shows the unsupported notice and opens nothing.
#[test]
fn the_key_on_an_older_server_shows_a_notice() {
    let config: Config =
        toml::from_str("[keys]\nworkspace_appearance = \"prefix+shift+i\"\n").expect("config");
    for methods in [None, Some(vec!["workspace.pin".to_string()])] {
        let mut state = state_with(three_spaces(), &config);
        state.set_endpoint_methods(methods.clone());
        for key in [
            crate::input::TerminalKey::new(KeyCode::Char('b'), KeyModifiers::CONTROL),
            crate::input::TerminalKey::new(KeyCode::Char('I'), KeyModifiers::SHIFT),
        ] {
            state.handle_raw_events(vec![RawInputEvent::Key(key)]);
        }
        assert!(state.overlay.is_none(), "{methods:?}");
        assert!(
            state
                .visible_endpoint_notice
                .as_ref()
                .is_some_and(|notice| notice.key.code == "workspace.set_appearance"),
            "{methods:?}"
        );
    }
}

#[test]
fn a_typed_letter_lists_its_own_glyphs_first() {
    let names = |typed: char| {
        let mut state = picker_state(None, None);
        press(&mut state, KeyCode::Char(typed));
        let cells = picker(&state).cells().into_iter().map(|cell| cell.name);
        cells.collect::<Vec<_>>()
    };
    // `cat` and `map` have an `a` in the middle too.
    assert_eq!(names('a')[..3], ["custom", "[a]", "(a)"]);
    assert_eq!(names('7'), ["custom", "[7]", "(7)"]);
}
