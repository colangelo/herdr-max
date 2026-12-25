//! A space's icon and colour in the sidebar (fork issue 528): the
//! `space_icon` token in space and agent rows.

use super::*;
use crate::protocol::{CellData, ClientWorkspaceAppearance};
use crossterm::event::{KeyCode, KeyModifiers};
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
    let frame = compose(&mut state_with(styled, &Config::default()));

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
    // C: a blank slot.
    assert_eq!(frame.cell(slot, yc).symbol, " ");
    assert_eq!(frame.cell(slot + 1, yc).symbol, " ");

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
    let (x, y) = (popup.x + 1, popup.y + 1);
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
    // The swatch row: none and 15 dots, blue (the 13th) underlined.
    assert!(inside(y + 4).contains("none"));
    assert_eq!(inside(y + 4).matches('●').count(), 15);
    assert_eq!(state.hits.appearance_swatches.len(), 16);
    let (blue, _) = state.hits.appearance_swatches[13];
    assert_ne!(
        frame.cell(blue.x, blue.y).modifier & ratatui::style::Modifier::UNDERLINED.bits(),
        0
    );
    // The grid: 8 columns of 6 rows, `terminal` under the cursor.
    assert_eq!(state.hits.appearance_glyphs.len(), 48);
    let columns: std::collections::BTreeSet<u16> = state
        .hits
        .appearance_glyphs
        .iter()
        .map(|(rect, _)| rect.x)
        .collect();
    assert_eq!(columns.len(), 8);
    let (first, _) = state.hits.appearance_glyphs[0];
    assert_eq!(frame.cell(first.x + 1, first.y).symbol, TERMINAL);
    assert_eq!(
        frame.cell(first.x, first.y).bg,
        fg(state.config.palette.accent)
    );
    assert!(inside(first.y + 6).contains("terminal"));
    // The buttons.
    let buttons = inside(popup.bottom() - 2);
    for label in ["↵ apply", "del clear", "esc cancel"] {
        assert!(buttons.contains(label), "{buttons}");
    }
    let _ = x;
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
    let (peach, _) = state.hits.appearance_swatches[7];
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
            glyph: Some("\u{f0169}".into()),
            color: Some(String::new()),
            clear: false,
        }]
    );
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
        Some("\u{f489}")
    );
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
