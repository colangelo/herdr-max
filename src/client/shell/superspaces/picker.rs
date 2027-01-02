//! The superspace picker, for `keys.superspace_picker`: the lines of the header in a
//! box with a search field, also where the header does not show.

use super::super::move_picker::{
    list_chord, matches_query, render_rule, render_scrollbar, reveal_scroll, Chord,
};
use super::super::palette::put_key_bar;
use super::super::render::{display_width, put_text};
use super::super::todo_panel::render_panel_shell;
use super::header::{Counts, LineLook};
use super::panes::Choice;
use super::*;
use crate::input::{KeybindAction, KeybindMatch};
use crate::protocol::CursorState;
use crossterm::event::{KeyEventKind, MouseButton, MouseEvent, MouseEventKind};

const WIDTH: u16 = 64;
const MAX_ROWS: usize = 16;
/// Title, search, rule.
const HEADER_ROWS: u16 = 3;
/// A blank row and the key bar.
const FOOTER_ROWS: u16 = 2;
const LEAD: &str = " ⌕ ";

/// A row of the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::client::shell) enum PickerRow {
    /// The superspace at this place, or `all`.
    Line(Option<usize>),
    /// Opens the form that makes a group. Always the last one.
    NewGroup,
}

#[derive(Debug, PartialEq, Eq)]
enum Selected {
    Line(Choice),
    NewGroup,
}

#[derive(Debug, Default)]
pub(in crate::client::shell) struct SuperspacePicker {
    query: TextEditor,
    /// `None` until the person moved: then it is the chosen one, or with a query the
    /// first match.
    selected: Option<Selected>,
    /// The first row when the selection was last moved.
    scroll: usize,
    /// The prefix was pressed in it.
    prefix: bool,
}

/// Where the last draw put it.
#[derive(Clone, Default, PartialEq)]
pub(in crate::client::shell) struct PickerHits {
    pub(in crate::client::shell) outer: Rect,
    pub(in crate::client::shell) rows: Vec<(Rect, PickerRow)>,
    /// The place of the first row in the list.
    start: usize,
}

impl SuperspacePicker {
    /// The superspaces that match, `all` first, and the row for a new one.
    fn rows(&self, superspaces: &Superspaces) -> Vec<PickerRow> {
        let places = superspaces.places();
        let query = self.query.trim();
        places
            .filter(|place| matches_query(&superspaces.title(*place), query))
            .map(PickerRow::Line)
            .chain([PickerRow::NewGroup])
            .collect()
    }

    /// The place in `rows` of the selected one.
    fn at(&self, rows: &[PickerRow], superspaces: &Superspaces) -> usize {
        let selected = match &self.selected {
            Some(Selected::Line(choice)) => superspaces.place_of(choice).map(PickerRow::Line),
            Some(Selected::NewGroup) => Some(PickerRow::NewGroup),
            None if self.query.trim().is_empty() => Some(PickerRow::Line(superspaces.chosen())),
            None => None,
        };
        let at = selected.and_then(|selected| rows.iter().position(|row| *row == selected));
        at.unwrap_or(0)
    }
}

/// Dims the screen and draws the picker on it.
pub(in crate::client::shell) fn render(
    buffer: &mut Buffer,
    picker: &SuperspacePicker,
    before: Option<&Choice>,
    endpoints: &[ClientShellEndpoint],
    active: &ClientEndpointId,
    config: &ClientShellConfig,
) -> Option<(PickerHits, CursorState)> {
    let palette = &config.palette;
    let superspaces = &config.superspaces;
    let screen = buffer.area;
    for y in screen.y..screen.bottom() {
        for x in screen.x..screen.right() {
            let cell = &mut buffer[(x, y)];
            cell.set_style(cell.style().add_modifier(Modifier::DIM));
        }
    }
    if screen.width < 12 || screen.height < 8 {
        return None;
    }
    let width = WIDTH.min(screen.width);
    // It keeps its height while the query leaves lines out.
    let rows = (superspaces.list.len() + 2).min(MAX_ROWS) as u16;
    let height = (HEADER_ROWS + rows + FOOTER_ROWS + 2).min(screen.height);
    let outer = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    let inner = render_panel_shell(buffer, outer, palette.accent, palette.panel_bg)?;
    let on = |color| Style::default().fg(color).bg(palette.panel_bg);
    let dim = on(palette.overlay0);

    let lines = picker.rows(superspaces);
    let title = on(palette.text).add_modifier(Modifier::BOLD);
    put_text(
        buffer,
        inner.x + 1,
        inner.y,
        inner.width - 1,
        "superspaces",
        title,
    );
    let all = superspaces.list.len() + 1;
    let found = lines.len() - 1;
    let count = if found == all {
        format!("{} superspaces", superspaces.list.len())
    } else {
        format!("{found} of {all}")
    };
    let count_width = display_width(&count);
    if count_width + 14 < inner.width {
        let x = inner.right() - 1 - count_width;
        put_text(buffer, x, inner.y, count_width, &count, dim);
    }

    let lead = on(palette.accent).add_modifier(Modifier::BOLD);
    put_text(buffer, inner.x, inner.y + 1, inner.width, LEAD, lead);
    let lead = display_width(LEAD);
    let field = Rect::new(inner.x + lead, inner.y + 1, inner.width - lead - 1, 1);
    if picker.query.is_empty() {
        put_text(buffer, field.x, field.y, field.width, "search", dim);
    } else {
        text_editor::render(buffer, field, &picker.query, on(palette.text));
    }
    let cursor = CursorState {
        x: field.x + picker.query.viewport(field.width).1,
        y: field.y,
        visible: true,
        shape: 0,
    };
    render_rule(buffer, inner.x + 1, inner.y + 2, inner.width - 2, palette);

    let list = Rect::new(
        inner.x,
        inner.y + HEADER_ROWS,
        inner.width,
        inner.height - HEADER_ROWS - FOOTER_ROWS,
    );
    let visible = usize::from(list.height);
    let at = picker.at(&lines, superspaces);
    let start = reveal_scroll(picker.scroll, at, visible, lines.len());
    let counts = Counts::of(superspaces, endpoints);
    let pane = header::pane_elsewhere(superspaces, endpoints, active);
    let gutter = u16::from(lines.len() > visible);
    let mut hits = PickerHits {
        outer,
        rows: Vec::new(),
        start,
    };
    for (row, line) in lines.iter().skip(start).take(visible).enumerate() {
        let rect = Rect::new(list.x, list.y + row as u16, list.width, 1);
        let look = if start + row == at {
            LineLook::Bar
        } else {
            LineLook::Plain
        };
        let text = Rect::new(rect.x, rect.y, rect.width - gutter - 1, 1);
        if look == LineLook::Bar {
            let bar = Style::default().bg(palette.accent);
            buffer.set_style(rect, bar);
        }
        match line {
            PickerRow::Line(place) => {
                counts.draw_line(buffer, text, superspaces, *place, pane, config, look);
            }
            PickerRow::NewGroup => {
                let name = match picker.query.trim() {
                    "" => " + new group".to_owned(),
                    query => format!(" + new group \u{201c}{query}\u{201d}"),
                };
                let name = crate::ui::text::truncate_end(&name, usize::from(text.width));
                let color = if look == LineLook::Bar {
                    palette.accent_foreground()
                } else {
                    palette.green
                };
                let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
                put_text(buffer, text.x, text.y, text.width, name.as_ref(), style);
            }
        }
        hits.rows.push((rect, *line));
    }
    render_scrollbar(buffer, list, start, lines.len(), palette);
    let footer = Rect::new(inner.x, inner.bottom() - 1, inner.width, 1);
    let mut keys = vec![("enter", "go"), ("↑↓", "move"), ("esc", "close")];
    let own = config.keybinds.keybinds.superspace_picker.labels();
    let back = before.map(|before| {
        let place = superspaces.place_of(before).flatten();
        format!("back to {}", superspaces.title(place))
    });
    if let (Some(own), Some(back)) = (own.first(), &back) {
        let cells = |(key, label): &(&str, &str)| display_width(key) + display_width(label) + 3;
        let used = 1 + keys.iter().map(cells).sum::<u16>();
        let fits = used + cells(&(own, back)) <= footer.width;
        keys.push((own, if fits { back } else { "go back" }));
    }
    put_key_bar(buffer, footer, &keys, palette);
    Some((hits, cursor))
}

impl ClientShellState {
    /// Selects `row` and leaves the rows where they are drawn.
    fn select_superspace(&mut self, row: PickerRow) -> bool {
        let selected = Some(match row {
            PickerRow::Line(place) => Selected::Line(self.config.superspaces.choice_at(place)),
            PickerRow::NewGroup => Selected::NewGroup,
        });
        let start = self.hits.superspace_picker.start;
        let Some(picker) = self.superspace_picker_mut() else {
            return false;
        };
        picker.scroll = start;
        let other = picker.selected != selected;
        picker.selected = selected;
        other
    }

    fn superspace_picker_mut(&mut self) -> Option<&mut SuperspacePicker> {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::SuperspacePicker(picker)) => Some(picker),
            _ => None,
        }
    }

    pub(super) fn open_superspace_picker(&mut self, outcome: &mut ClientShellInput) {
        if matches!(
            self.mode,
            ClientShellMode::Prefix | ClientShellMode::Navigate | ClientShellMode::Resize
        ) {
            self.close_pane_labels();
            self.mode = self.copy_or_terminal_mode();
            self.navigate_workspace_id = None;
        }
        self.overlay = Some(ClientShellOverlay::SuperspacePicker(
            SuperspacePicker::default(),
        ));
        outcome.repaint = true;
    }

    fn close_superspace_picker(&mut self, outcome: &mut ClientShellInput) {
        if self.superspace_picker_mut().is_some() {
            self.overlay = None;
            outcome.repaint = true;
        }
    }

    /// Goes back to the superspace before, or only closes the picker.
    fn superspace_back(&mut self, outcome: &mut ClientShellInput) {
        self.close_superspace_picker(outcome);
        let before = self.superspace_before();
        let place = before.and_then(|before| self.config.superspaces.place_of(&before));
        if let Some(place) = place {
            self.go_to_superspace(place, outcome);
        }
    }

    pub(in crate::client::shell) fn insert_superspace_picker_text(&mut self, text: &str) -> bool {
        let Some(picker) = self.superspace_picker_mut() else {
            return false;
        };
        if picker.query.insert(text) {
            picker.selected = None;
        }
        true
    }

    /// Moves the selection, and stops at the ends.
    fn step_superspace_picker(&mut self, chord: Chord) {
        let superspaces = &self.config.superspaces;
        let visible = self.hits.superspace_picker.rows.len();
        let Some(ClientShellOverlay::SuperspacePicker(picker)) = self.overlay.as_ref() else {
            return;
        };
        let rows = picker.rows(superspaces);
        let at = chord.target(picker.at(&rows, superspaces), visible, rows.len());
        if let Some(row) = rows.get(at) {
            self.select_superspace(*row);
        }
    }

    fn accept_superspace_picker(&mut self, outcome: &mut ClientShellInput) {
        let superspaces = &self.config.superspaces;
        let Some(ClientShellOverlay::SuperspacePicker(picker)) = self.overlay.as_ref() else {
            return;
        };
        let rows = picker.rows(superspaces);
        let row = rows.get(picker.at(&rows, superspaces)).copied();
        let name = picker.query.trim().to_owned();
        self.close_superspace_picker(outcome);
        match row {
            Some(PickerRow::Line(place)) => self.go_to_superspace(place, outcome),
            Some(PickerRow::NewGroup) => self.open_new_group(&name, outcome),
            None => {}
        }
    }

    pub(in crate::client::shell) fn route_superspace_picker_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        // The key that opened it can still be down, and must not go back at once.
        let held = key.kind == KeyEventKind::Repeat;
        let after_prefix = match self.superspace_picker_mut() {
            Some(picker) if !held => std::mem::take(&mut picker.prefix),
            _ => false,
        };
        let keybinds = &self.config.keybinds;
        if after_prefix {
            let binding = crate::input::resolve_prefix_binding(&keybinds.keybinds, key);
            if matches!(
                binding,
                Some(KeybindMatch::Action(KeybindAction::SuperspacePicker))
            ) {
                self.superspace_back(outcome);
            } else if let Some(binding) = binding {
                self.close_superspace_picker(outcome);
                self.open_repeat_window(&binding, self.mode);
                self.record_binding(binding, outcome);
            }
            return;
        }
        if keybinds.keybinds.superspace_picker.matches_direct_key(key) {
            if !held {
                self.superspace_back(outcome);
            }
            return;
        }
        if keybinds.matches_prefix(key) {
            if let Some(picker) = self.superspace_picker_mut().filter(|_| !held) {
                picker.prefix = true;
            }
            return;
        }
        let Some(picker) = self.superspace_picker_mut() else {
            return;
        };
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        match (code, list_chord(code, modifiers, true)) {
            (KeyCode::Esc, _) if picker.query.is_empty() => self.close_superspace_picker(outcome),
            (KeyCode::Esc, _) => {
                picker.query.clear();
                picker.selected = None;
                outcome.repaint = true;
            }
            (KeyCode::Enter, _) => self.accept_superspace_picker(outcome),
            (_, Some(chord)) => {
                self.step_superspace_picker(chord);
                outcome.repaint = true;
            }
            _ => {
                if let Some(changed) = picker.query.handle_key(key) {
                    if changed {
                        picker.selected = None;
                    }
                    outcome.repaint = true;
                }
            }
        }
    }

    /// A click on a line chooses it and one outside closes the picker. The wheel and
    /// the pointer move the selection.
    pub(in crate::client::shell) fn route_superspace_picker_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        let point = (mouse.column, mouse.row);
        let mut rows = self.hits.superspace_picker.rows.iter();
        let row = rows.find(|(rect, _)| contains(*rect, point));
        let row = row.map(|(_, row)| *row);
        match mouse.kind {
            MouseEventKind::Moved => {
                if let Some(row) = row {
                    outcome.repaint |= self.select_superspace(row);
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = mouse.kind == MouseEventKind::ScrollUp;
                self.step_superspace_picker(if up { Chord::Prev } else { Chord::Next });
                outcome.repaint = true;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(row) = row {
                    self.select_superspace(row);
                    self.accept_superspace_picker(outcome);
                } else if !contains(self.hits.superspace_picker.outer, point) {
                    self.close_superspace_picker(outcome);
                }
            }
            _ => {}
        }
    }
}
