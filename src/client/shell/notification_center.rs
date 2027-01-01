//! The notification center (fork 1b621bb3, cb44a453, 80bd43fd, bc7f367e,
//! e80de3f8, 397e8f23, e37c637d, b61c92cc): the server's retained
//! notification log as a panel under the tab bar (or above a bottom-right
//! indicator), with per-entry read state. The entries are drawn as one row per
//! space in the sections "needs you", "finished" and "notes" (fork issue
//! 543).
//!
//! The log is the server's: the panel lists it with `notification.list`,
//! marks entries read with `notification.mark_seen_many` (or, on a server
//! without it, one entry with `notification.mark_seen`) and empties it with
//! `notification.clear`, and fetches it again when the log summary in the
//! snapshot facts moves. Opening the panel reads nothing; only activating a
//! row or `r` does.

use super::render::{display_width, put_text};
use super::todo_panel::render_panel_shell;
use super::*;
use crate::api::schema::{
    EmptyParams, Method, NotificationInfo, NotificationKind, NotificationMarkSeenManyParams,
    NotificationMarkSeenParams, PaneTarget,
};
use crate::config::NotificationCenterPositionConfig;
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::style::Color;

/// Lines the list shows, headings included, before it scrolls.
const MAX_ROWS: usize = 12;
const MIN_WIDTH: u16 = 30;
const MAX_WIDTH: u16 = 60;
const EMPTY_CONTENT_WIDTH: usize = 16;
const FOOTER_ROWS: u16 = 2;
const BUTTON_GAP: u16 = 2;
/// The blank cells before a row's icon.
const ROW_INDENT: u16 = 2;
/// The two cells of a space's icon and the blank one after them.
const ICON_SLOT: u16 = 3;
/// The blank cells between the texts of a row.
const TEXT_GAP: u16 = 2;
/// Cells of the text under a note: the widest panel, less its frame, the
/// indent and a blank cell at the end.
const NOTE_WIDTH: usize = (MAX_WIDTH - 2 - ROW_INDENT - ROW_INDENT - 1) as usize;
/// Lines of the text under a note, at most.
const NOTE_LINES: usize = 10;

const MARK_SEEN_MANY: &str = "notification.mark_seen_many";

/// In the order they are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    NeedsYou,
    Finished,
    Notes,
}

impl Section {
    fn of(kind: NotificationKind) -> Self {
        match kind {
            NotificationKind::NeedsAttention => Self::NeedsYou,
            NotificationKind::Finished => Self::Finished,
            NotificationKind::UpdateInstalled => Self::Notes,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::NeedsYou => "NEEDS YOU",
            Self::Finished => "FINISHED",
            Self::Notes => "NOTES",
        }
    }

    fn color(self, p: &Palette) -> Color {
        match self {
            Self::NeedsYou => p.red,
            Self::Finished => p.green,
            Self::Notes => p.accent,
        }
    }
}

/// What a row stands for within its section.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Subject {
    Space(String),
    /// A note, or an entry about no space: the same text again is the same row.
    Note {
        title: String,
        context: String,
    },
}

/// One drawn row: the entries of one subject in one section.
#[derive(Clone, Debug)]
struct CenterRow {
    section: Section,
    subject: Subject,
    newest: NotificationInfo,
    total: usize,
    /// Newest first.
    unread_ids: Vec<u64>,
}

impl CenterRow {
    fn is_read(&self) -> bool {
        self.unread_ids.is_empty()
    }

    /// The text under a note whose text does not fit beside its title; none
    /// for every other row.
    fn texts(&self) -> Vec<String> {
        let Subject::Note { title, context } = &self.subject else {
            return Vec::new();
        };
        if self.section != Section::Notes || context.is_empty() {
            return Vec::new();
        }
        let beside = usize::from(display_width(title) + TEXT_GAP + display_width(context));
        if !context.contains('\n') && beside + 6 <= NOTE_WIDTH {
            return Vec::new();
        }
        let lines = context.split('\n').collect::<Vec<_>>();
        super::todo_text::wrap_layout(context, NOTE_WIDTH)
            .into_iter()
            .take(NOTE_LINES)
            .map(|row| lines[row.line][row.start..row.end].to_owned())
            .collect()
    }
}

/// `entries`, newest first, as the rows the panel draws: section by section,
/// what has something unread first, then the newest first.
fn group_entries(entries: Vec<NotificationInfo>) -> Vec<CenterRow> {
    let mut rows: Vec<CenterRow> = Vec::new();
    for entry in entries {
        let section = Section::of(entry.kind);
        let subject = match &entry.workspace_id {
            Some(workspace_id) if section != Section::Notes => Subject::Space(workspace_id.clone()),
            _ => Subject::Note {
                title: entry.title.clone(),
                context: entry.context.clone(),
            },
        };
        let unread_id = (!entry.read).then_some(entry.id);
        match rows
            .iter_mut()
            .find(|row| row.section == section && row.subject == subject)
        {
            Some(row) => {
                row.total += 1;
                row.unread_ids.extend(unread_id);
            }
            None => rows.push(CenterRow {
                section,
                subject,
                newest: entry,
                total: 1,
                unread_ids: unread_id.into_iter().collect(),
            }),
        }
    }
    rows.sort_by_key(|row| (row.section, row.is_read()));
    rows
}

/// One line of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CenterLine {
    Heading(Section),
    /// An index into the center's rows.
    Row(usize),
    /// A line of the text under a note: its row and its place in that text.
    Text(usize, usize),
}

impl CenterLine {
    fn row(self) -> Option<usize> {
        match self {
            Self::Heading(_) => None,
            Self::Row(index) | Self::Text(index, _) => Some(index),
        }
    }
}

#[derive(Debug)]
pub(super) struct ClientNotificationCenterOverlay {
    pub(super) boot_id: String,
    rows: Vec<CenterRow>,
    /// The log summary the list was fetched at; `None` until it lands.
    loaded: Option<(usize, usize, u64)>,
    list_in_flight: bool,
    /// An index into `rows`.
    pub(super) selected: usize,
    /// The first line shown; headings count.
    scroll: usize,
    hovered_button: Option<NotificationButton>,
    /// The entry to select once the list lands.
    reveal: Option<u64>,
}

impl ClientNotificationCenterOverlay {
    pub(super) fn new(boot_id: String) -> Self {
        Self {
            boot_id,
            rows: Vec::new(),
            loaded: None,
            list_in_flight: false,
            selected: 0,
            scroll: 0,
            hovered_button: None,
            reveal: None,
        }
    }

    /// Take a fetched log. The selection stays on its section and space when
    /// that row is still there, else at its place in the list.
    pub(super) fn set_entries(&mut self, entries: Vec<NotificationInfo>, visible: usize) {
        let rows = group_entries(entries);
        let revealed = self.reveal.take().and_then(|id| {
            rows.iter()
                .position(|row| row.newest.id == id || row.unread_ids.contains(&id))
        });
        let kept = self.rows.get(self.selected).and_then(|selected| {
            rows.iter()
                .position(|row| row.section == selected.section && row.subject == selected.subject)
        });
        self.selected = revealed
            .or(kept)
            .unwrap_or(self.selected)
            .min(rows.len().saturating_sub(1));
        self.rows = rows;
        self.scroll = self.window_start(&self.lines(), visible);
    }

    fn lines(&self) -> Vec<CenterLine> {
        let mut lines = Vec::with_capacity(self.rows.len() + 3);
        let mut section = None;
        for (index, row) in self.rows.iter().enumerate() {
            if section != Some(row.section) {
                section = Some(row.section);
                lines.push(CenterLine::Heading(row.section));
            }
            lines.push(CenterLine::Row(index));
            if !row.is_read() || index == self.selected {
                let texts = 0..row.texts().len();
                lines.extend(texts.map(|text| CenterLine::Text(index, text)));
            }
        }
        lines
    }

    fn selected_line(&self, lines: &[CenterLine]) -> usize {
        lines
            .iter()
            .position(|line| *line == CenterLine::Row(self.selected))
            .unwrap_or(0)
    }

    /// The first line to show: the scroll, moved only as far as the end of the
    /// list and the selected row need.
    fn window_start(&self, lines: &[CenterLine], visible: usize) -> usize {
        let start = self.scroll.min(lines.len().saturating_sub(visible));
        let selected = self.selected_line(lines);
        // As much of the text under it as there is room for comes along.
        let last = lines
            .iter()
            .rposition(|line| line.row() == Some(self.selected))
            .unwrap_or(selected);
        if visible > 0 && last >= start + visible {
            (last + 1 - visible).min(selected)
        } else {
            start.min(selected)
        }
    }

    /// Select a row and scroll to it. The first row of a section brings its
    /// heading along.
    fn select(&mut self, index: usize, visible: usize) {
        self.selected = index;
        let lines = self.lines();
        self.scroll = self.window_start(&lines, visible);
        let selected = self.selected_line(&lines);
        if visible > 1
            && selected == self.scroll
            && selected > 0
            && matches!(lines[selected - 1], CenterLine::Heading(_))
        {
            self.scroll -= 1;
        }
    }

    /// The count after a section's name: its rows, called spaces where that is
    /// what they all are.
    fn section_count(&self, section: Section) -> String {
        let rows = || self.rows.iter().filter(|row| row.section == section);
        let count = rows().count();
        let spaces = section == Section::Finished
            && rows().all(|row| matches!(row.subject, Subject::Space(_)));
        match (spaces, count) {
            (true, 1) => "1 space".to_string(),
            (true, _) => format!("{count} spaces"),
            (false, _) => count.to_string(),
        }
    }
}

/// What a row says, with the names and looks of the spaces as they are now.
struct RowText<'a> {
    /// `None` when no space of the server has an icon or a colour.
    icon: Option<&'a str>,
    /// The space's own colour.
    tint: Option<Color>,
    /// The space has an icon or a colour; without one the slot stays dim.
    has_look: bool,
    name: &'a str,
    detail: &'a str,
    count: String,
}

impl<'a> RowText<'a> {
    fn new(row: &'a CenterRow, snapshot: Option<&'a ClientShellSnapshot>) -> Self {
        let newest = &row.newest;
        let space = match &row.subject {
            Subject::Space(workspace_id) => snapshot.and_then(|snapshot| {
                snapshot
                    .workspaces
                    .iter()
                    .find(|workspace| workspace.workspace_id == *workspace_id)
            }),
            Subject::Note { .. } => None,
        };
        let (name, detail) = match (&row.subject, space) {
            (Subject::Note { .. }, _) if !row.texts().is_empty() => (newest.title.as_str(), ""),
            (Subject::Note { .. }, _) => (newest.title.as_str(), newest.context.as_str()),
            (Subject::Space(_), Some(space)) => (space.label.as_str(), newest.title.as_str()),
            (Subject::Space(_), None) if newest.context.is_empty() => (newest.title.as_str(), ""),
            (Subject::Space(_), None) => (newest.context.as_str(), newest.title.as_str()),
        };
        // "Finished" is what the heading says already.
        let detail = match row.section {
            Section::Finished => "",
            Section::NeedsYou | Section::Notes => detail,
        };
        let entries = if row.is_read() {
            row.total
        } else {
            row.unread_ids.len()
        };
        let look = space.and_then(|space| {
            snapshot?
                .resource_facts
                .as_ref()?
                .workspace_appearance
                .as_ref()?
                .get(&space.workspace_id)
        });
        let icon = snapshot
            .filter(|snapshot| super::sidebar::has_space_appearance(snapshot))
            .and_then(|snapshot| {
                let workspace_id = space.map_or("", |space| space.workspace_id.as_str());
                super::sidebar::space_icon(snapshot, workspace_id, true)
            })
            .map(|icon| icon.glyph);
        Self {
            icon,
            tint: look
                .and_then(|look| look.color.as_deref())
                .and_then(crate::workspace::appearance::color_rgb)
                .map(|(red, green, blue)| Color::Rgb(red, green, blue)),
            has_look: look.is_some(),
            name,
            detail,
            count: if entries > 1 {
                format!("×{entries}")
            } else {
                String::new()
            },
        }
    }

    /// The cells before the name.
    fn lead(&self) -> u16 {
        if self.icon.is_some() {
            ROW_INDENT + ICON_SLOT
        } else {
            ROW_INDENT
        }
    }

    fn width(&self) -> usize {
        let after = |text: &str| match usize::from(display_width(text)) {
            0 => 0,
            width => usize::from(TEXT_GAP) + width,
        };
        usize::from(self.lead())
            + usize::from(display_width(self.name))
            + after(self.detail)
            + after(&self.count)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotificationButton {
    MarkRead,
    Clear,
    Close,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct NotificationCenterLayout {
    pub(super) outer: Rect,
    pub(super) inner: Rect,
    pub(super) list: Rect,
    /// The first line shown.
    start: usize,
    /// Each row drawn, with its index; the headings are not among them.
    rows: Vec<(Rect, usize)>,
    pub(super) footer_row: Option<Rect>,
    pub(super) buttons: Vec<(Rect, NotificationButton)>,
}

impl NotificationCenterLayout {
    fn row_at(&self, x: u16, y: u16) -> Option<usize> {
        self.rows
            .iter()
            .find(|(rect, _)| super::contains(*rect, (x, y)))
            .map(|(_, index)| *index)
    }
}

fn button_text(button: NotificationButton) -> &'static str {
    match button {
        NotificationButton::MarkRead => " r mark read ",
        NotificationButton::Clear => " c clear all ",
        NotificationButton::Close => " esc close ",
    }
}

fn footer_width() -> u16 {
    [
        NotificationButton::MarkRead,
        NotificationButton::Clear,
        NotificationButton::Close,
    ]
    .iter()
    .map(|button| display_width(button_text(*button)))
    .sum::<u16>()
        + 2 * BUTTON_GAP
}

/// `mark read` drops first when the row is too narrow; the other two never.
fn footer_buttons(row: Rect) -> Vec<(Rect, NotificationButton)> {
    let mut buttons = vec![
        NotificationButton::MarkRead,
        NotificationButton::Clear,
        NotificationButton::Close,
    ];
    let total = |buttons: &[NotificationButton]| {
        buttons
            .iter()
            .map(|button| display_width(button_text(*button)))
            .sum::<u16>()
            + BUTTON_GAP * buttons.len().saturating_sub(1) as u16
    };
    if total(&buttons) > row.width {
        buttons.retain(|button| *button != NotificationButton::MarkRead);
    }
    if row.width == 0 {
        return Vec::new();
    }
    let mut x = row.x + row.width.saturating_sub(total(&buttons)) / 2;
    buttons
        .into_iter()
        .map(|button| {
            let width = display_width(button_text(button)).min(row.right().saturating_sub(x));
            let rect = Rect::new(x, row.y, width, 1);
            x = x.saturating_add(width + BUTTON_GAP).min(row.right());
            (rect, button)
        })
        .collect()
}

/// The panel's layout: right-aligned to `anchor` (the tab bar), below it at
/// the top-right, or above the floating `indicator` at the bottom-right.
pub(super) fn notification_center_layout(
    center: &ClientNotificationCenterOverlay,
    snapshot: Option<&ClientShellSnapshot>,
    anchor: Rect,
    indicator: Rect,
    position: NotificationCenterPositionConfig,
    screen: Rect,
) -> Option<NotificationCenterLayout> {
    if screen.width == 0 || screen.height == 0 {
        return None;
    }
    let anchor = if anchor.width > 0 {
        anchor
    } else {
        Rect::new(screen.x, screen.y, screen.width, 0)
    };
    let lines = center.lines();
    let unfolded = lines
        .iter()
        .any(|line| matches!(line, CenterLine::Text(..)))
        .then_some(usize::from(MAX_WIDTH));
    let rows_width = center
        .rows
        .iter()
        .map(|row| RowText::new(row, snapshot).width())
        .chain(unfolded)
        .max()
        .unwrap_or(EMPTY_CONTENT_WIDTH + usize::from(ROW_INDENT))
        // The frame, and the age with a blank cell on both sides.
        + 2
        + 5;
    let footer_rows = if center.rows.is_empty() {
        0
    } else {
        FOOTER_ROWS
    };
    let wanted = if footer_rows > 0 {
        rows_width.max(usize::from(footer_width()) + 2)
    } else {
        rows_width
    };
    let width = (wanted.clamp(usize::from(MIN_WIDTH), usize::from(MAX_WIDTH)) as u16)
        .min(screen.width.max(1));
    let rows = lines.len().clamp(1, MAX_ROWS) as u16;
    let height = (rows + 2 + footer_rows).min(screen.height.max(1));
    let x = anchor.right().saturating_sub(width).max(screen.x);
    let bottom = screen.bottom().saturating_sub(height);
    let top = match position {
        NotificationCenterPositionConfig::TopRight => anchor.bottom(),
        NotificationCenterPositionConfig::BottomRight if indicator.width > 0 => {
            indicator.y.saturating_sub(height)
        }
        NotificationCenterPositionConfig::BottomRight => bottom,
    };
    let y = top.min(bottom).max(screen.y);
    let outer = Rect::new(x, y, width, height);
    let inner = Rect::new(
        outer.x.saturating_add(1),
        outer.y.saturating_add(1),
        outer.width.saturating_sub(2),
        outer.height.saturating_sub(2),
    );
    let (list, footer_row) = if footer_rows > 0 && inner.width > 0 && inner.height >= FOOTER_ROWS {
        (
            Rect::new(inner.x, inner.y, inner.width, inner.height - FOOTER_ROWS),
            Some(Rect::new(inner.x, inner.bottom() - 1, inner.width, 1)),
        )
    } else {
        (inner, None)
    };
    let start = center.window_start(&lines, usize::from(list.height));
    let rows = (list.y..list.bottom())
        .zip(&lines[start..])
        .filter_map(|(y, line)| Some((Rect::new(list.x, y, list.width, 1), line.row()?)))
        .collect();
    Some(NotificationCenterLayout {
        outer,
        inner,
        list,
        start,
        rows,
        footer_row,
        buttons: footer_row.map(footer_buttons).unwrap_or_default(),
    })
}

fn render_heading(b: &mut Buffer, line: Rect, section: Section, count: &str, p: &Palette) {
    let right = line.right().saturating_sub(1);
    let mut x = line.x + 1;
    let mut put = |b: &mut Buffer, text: &str, style: Style| {
        put_text(b, x, line.y, right.saturating_sub(x), text, style);
        x = x.saturating_add(display_width(text) + 1).min(right);
        x
    };
    let color = section.color(p);
    put(
        b,
        section.name(),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    );
    let rule_x = put(b, count, Style::default().fg(p.text));
    // A colour the terminal names cannot be thinned.
    let rule = super::sidebar_overflow::lift(p.panel_bg, color, 45).unwrap_or(color);
    let rule_width = right.saturating_sub(rule_x);
    put(
        b,
        &"─".repeat(usize::from(rule_width)),
        Style::default().fg(rule),
    );
}

fn render_row(
    b: &mut Buffer,
    line: Rect,
    row: &CenterRow,
    text: &RowText<'_>,
    selected: bool,
    now_unix: u64,
    p: &Palette,
) {
    let read = row.is_read();
    let dim = Style::default().fg(p.overlay0);
    let named = Style::default().fg(text.tint.unwrap_or(p.text));
    let (icon_style, name_style, detail_style, age_style) = if selected {
        let band = Style::default().fg(p.accent_foreground()).bg(p.accent);
        b.set_style(line, band);
        (band, band, band, band)
    } else if read {
        (dim, dim, dim, dim)
    } else {
        let icon = if text.has_look { named } else { dim };
        (icon, named, Style::default().fg(p.subtext0), dim)
    };
    let name_style = if read {
        name_style
    } else {
        name_style.add_modifier(Modifier::BOLD)
    };

    let age = crate::ui::text::relative_time_label(now_unix, row.newest.posted_at_unix);
    let age_width = display_width(&age);
    let age_x = line.right().saturating_sub(age_width + 1).max(line.x);
    if let Some(icon) = text.icon {
        put_text(
            b,
            line.x + ROW_INDENT,
            line.y,
            line.width.saturating_sub(ROW_INDENT).min(ICON_SLOT - 1),
            icon,
            icon_style,
        );
    }

    // Too narrow, a row loses its detail first, then its count, and only then
    // is the name cut.
    let mut x = line.x + text.lead();
    let budget = usize::from(age_x.saturating_sub(1).saturating_sub(x));
    let name = crate::ui::text::truncate_end(text.name, budget);
    let gap = usize::from(TEXT_GAP);
    let left = budget - usize::from(display_width(&name));
    let count_width = usize::from(display_width(&text.count)) + gap;
    let count = if count_width <= left { &text.count } else { "" };
    let left = if count.is_empty() {
        left
    } else {
        left - count_width
    };
    let detail = if left < gap + 4 {
        String::new()
    } else {
        crate::ui::text::truncate_end(text.detail, left - gap)
    };
    for (text, style) in [
        (name.as_str(), name_style),
        (detail.as_str(), detail_style),
        (count, detail_style),
    ] {
        if text.is_empty() {
            continue;
        }
        let width = display_width(text);
        put_text(b, x, line.y, width, text, style);
        x += width + TEXT_GAP;
    }
    put_text(b, age_x, line.y, age_width, &age, age_style);
}

pub(super) fn render_notification_center(
    b: &mut Buffer,
    center: &ClientNotificationCenterOverlay,
    snapshot: Option<&ClientShellSnapshot>,
    anchor: Rect,
    indicator: Rect,
    position: NotificationCenterPositionConfig,
    now_unix: u64,
    p: &Palette,
) -> Option<NotificationCenterLayout> {
    // Nothing until the first list lands.
    center.loaded?;
    let layout = notification_center_layout(center, snapshot, anchor, indicator, position, b.area)?;
    render_panel_shell(b, layout.outer, p.accent, p.panel_bg)?;
    if center.rows.is_empty() {
        put_text(
            b,
            layout.inner.x,
            layout.inner.y,
            layout.inner.width,
            " no notifications",
            Style::default().fg(p.overlay0),
        );
        return Some(layout);
    }
    let lines = center.lines();
    for (y, line) in (layout.list.y..layout.list.bottom()).zip(&lines[layout.start..]) {
        let rect = Rect::new(layout.list.x, y, layout.list.width, 1);
        match *line {
            CenterLine::Heading(section) => {
                render_heading(b, rect, section, &center.section_count(section), p);
            }
            CenterLine::Row(index) => {
                let row = &center.rows[index];
                let text = RowText::new(row, snapshot);
                render_row(b, rect, row, &text, index == center.selected, now_unix, p);
            }
            CenterLine::Text(index, text) => {
                let row = &center.rows[index];
                let color = if row.is_read() && index != center.selected {
                    p.overlay0
                } else {
                    p.subtext0
                };
                let x = rect.x + ROW_INDENT + ROW_INDENT;
                put_text(
                    b,
                    x,
                    y,
                    rect.right().saturating_sub(x),
                    &row.texts()[text],
                    Style::default().fg(color),
                );
            }
        }
    }
    for (rect, button) in &layout.buttons {
        let style = if center.hovered_button == Some(*button) {
            Style::default()
                .fg(p.accent_foreground())
                .bg(p.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(p.text)
                .bg(p.surface0)
                .add_modifier(Modifier::BOLD)
        };
        b.set_style(*rect, style);
        let text = button_text(*button);
        let width = display_width(text).min(rect.width);
        put_text(
            b,
            rect.x + (rect.width - width) / 2,
            rect.y,
            width,
            text,
            style,
        );
    }
    Some(layout)
}

/// The log summary in the snapshot facts: total, unread and newest id.
fn log_summary(snapshot: &ClientShellSnapshot) -> Option<(usize, usize, u64)> {
    let summary = snapshot.resource_facts.as_ref()?.notifications.as_ref()?;
    Some((summary.total, summary.unread, summary.latest_id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CenterAction {
    Activate,
    MarkAllRead,
    Clear,
    Close,
}

impl ClientShellState {
    fn notification_center_mut(&mut self) -> Option<&mut ClientNotificationCenterOverlay> {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::NotificationCenter(center)) => Some(center),
            _ => None,
        }
    }

    /// The indicator's toggle: open the center, or close it when it is open.
    pub(super) fn toggle_notification_center(&mut self, outcome: &mut ClientShellInput) {
        if matches!(
            self.overlay,
            Some(ClientShellOverlay::NotificationCenter(_))
        ) {
            self.overlay = None;
            outcome.repaint = true;
            return;
        }
        self.open_notification_center(outcome);
    }

    /// Open the center on the entry `id`.
    pub(super) fn open_notification_center_at(&mut self, id: u64, outcome: &mut ClientShellInput) {
        self.open_notification_center(outcome);
        if let Some(center) = self.notification_center_mut() {
            center.reveal = Some(id);
        }
    }

    pub(super) fn open_notification_center(&mut self, outcome: &mut ClientShellInput) {
        let Some(boot_id) = self
            .snapshot
            .as_deref()
            .map(|snapshot| snapshot.boot_id.clone())
        else {
            return;
        };
        self.overlay = Some(ClientShellOverlay::NotificationCenter(
            ClientNotificationCenterOverlay::new(boot_id),
        ));
        self.request_notification_list(outcome);
        outcome.repaint = true;
    }

    fn request_notification_list(&mut self, outcome: &mut ClientShellInput) {
        let Some(summary) = self.snapshot.as_deref().map(log_summary) else {
            return;
        };
        if self
            .notification_center_mut()
            .is_none_or(|center| center.list_in_flight)
        {
            return;
        }
        if self.push_endpoint_method_with_kind(
            Method::NotificationList(EmptyParams::default()),
            PendingEndpointKind::NotificationList {
                summary: summary.unwrap_or_default(),
            },
            outcome,
        ) {
            if let Some(center) = self.notification_center_mut() {
                center.list_in_flight = true;
            }
        }
    }

    /// Close the center when its server boot is gone; fetch the log again when
    /// its summary moved. Runs from the client's timer, never from render.
    pub(crate) fn tick_notification_center(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::NotificationCenter(center)) = self.overlay.as_ref() else {
            return;
        };
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        if snapshot.boot_id != center.boot_id {
            self.overlay = None;
            outcome.repaint = true;
            return;
        }
        if center.list_in_flight {
            return;
        }
        let summary = log_summary(snapshot).unwrap_or_default();
        if center.loaded != Some(summary) {
            self.request_notification_list(outcome);
        }
    }

    pub(super) fn handle_notification_list_result(
        &mut self,
        summary: (usize, usize, u64),
        result: Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
    ) -> bool {
        let visible = self.visible_notification_rows();
        let Some(center) = self.notification_center_mut() else {
            return false;
        };
        center.list_in_flight = false;
        center.loaded = Some(summary);
        let Ok(crate::api::schema::ResponseResult::NotificationList { notifications, .. }) = result
        else {
            return false;
        };
        center.set_entries(notifications, visible);
        true
    }

    /// After a change lands, fetch the log at once.
    pub(super) fn handle_notification_mutation_result(
        &mut self,
        ok: bool,
        outcome: &mut ClientShellInput,
    ) {
        if ok && self.notification_center_mut().is_some() {
            self.request_notification_list(outcome);
        }
    }

    fn visible_notification_rows(&self) -> usize {
        self.hits
            .notification_center
            .as_ref()
            .map(|layout| usize::from(layout.list.height))
            .unwrap_or(MAX_ROWS)
    }

    fn move_notification_selection(&mut self, target: impl FnOnce(usize, usize, usize) -> usize) {
        let visible = self.visible_notification_rows();
        let Some(center) = self.notification_center_mut() else {
            return;
        };
        let Some(last) = center.rows.len().checked_sub(1) else {
            return;
        };
        let index = target(center.selected, last, visible).min(last);
        center.select(index, visible);
    }

    fn apply_notification_action(&mut self, action: CenterAction, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        match action {
            CenterAction::Close => self.overlay = None,
            CenterAction::MarkAllRead => {
                self.push_endpoint_method_with_kind(
                    Method::NotificationMarkSeen(NotificationMarkSeenParams { id: None }),
                    PendingEndpointKind::NotificationMutation,
                    outcome,
                );
            }
            CenterAction::Clear => {
                if let Some(center) = self.notification_center_mut() {
                    center.selected = 0;
                    center.scroll = 0;
                    center.hovered_button = None;
                }
                self.push_endpoint_method_with_kind(
                    Method::NotificationClear(EmptyParams::default()),
                    PendingEndpointKind::NotificationMutation,
                    outcome,
                );
            }
            CenterAction::Activate => self.activate_notification(outcome),
        }
    }

    /// Open the selected row: its unread entries are marked read, the panel
    /// closes, and the newest entry's pane is focused when it still exists. A
    /// note about no pane is marked read and stays open; any other row about
    /// no space, or about one that is gone, does nothing.
    fn activate_notification(&mut self, outcome: &mut ClientShellInput) {
        let Some(row) = self
            .notification_center_mut()
            .and_then(|center| center.rows.get(center.selected).cloned())
        else {
            return;
        };
        let space_alive = row
            .newest
            .workspace_id
            .as_ref()
            .is_some_and(|workspace_id| {
                self.snapshot.as_deref().is_some_and(|snapshot| {
                    snapshot
                        .workspaces
                        .iter()
                        .any(|workspace| workspace.workspace_id == *workspace_id)
                })
            });
        if !space_alive && row.section != Section::Notes {
            return;
        }
        // An older server marks one entry at a time: the newest unread one.
        let mark = match row.unread_ids.as_slice() {
            [] => None,
            [_, _, ..] if self.endpoint_advertises_additive_method(MARK_SEEN_MANY) => Some(
                Method::NotificationMarkSeenMany(NotificationMarkSeenManyParams {
                    ids: row.unread_ids,
                }),
            ),
            [newest, ..] => Some(Method::NotificationMarkSeen(NotificationMarkSeenParams {
                id: Some(*newest),
            })),
        };
        if let Some(mark) = mark {
            self.push_endpoint_method_with_kind(
                mark,
                PendingEndpointKind::NotificationMutation,
                outcome,
            );
        }
        if !space_alive {
            return;
        }
        self.overlay = None;
        self.mode = ClientShellMode::Terminal;
        if let Some(pane_id) = row.newest.pane_id {
            self.push_endpoint_method(Method::PaneFocus(PaneTarget { pane_id }), outcome);
        }
    }

    pub(super) fn route_notification_center_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        if key.kind == crossterm::event::KeyEventKind::Release {
            return;
        }
        let (code, modifiers) = match key.code {
            KeyCode::Char(c) if key.modifiers == KeyModifiers::SHIFT && c.is_ascii_alphabetic() => {
                (KeyCode::Char(c.to_ascii_lowercase()), KeyModifiers::NONE)
            }
            code => (code, key.modifiers),
        };
        let bare = modifiers.is_empty();
        let ctrl = modifiers == KeyModifiers::CONTROL;
        let action = match code {
            KeyCode::Enter => Some(CenterAction::Activate),
            KeyCode::Esc => Some(CenterAction::Close),
            KeyCode::Char('c') if bare => Some(CenterAction::Clear),
            KeyCode::Char('r') if bare => Some(CenterAction::MarkAllRead),
            KeyCode::Char('q') if bare => Some(CenterAction::Close),
            _ => None,
        };
        if let Some(action) = action {
            self.apply_notification_action(action, outcome);
            return;
        }
        let half = |visible: usize| (visible / 2).max(1);
        let moved = match code {
            KeyCode::Up if bare => Some(-1),
            KeyCode::Char('k') if bare => Some(-1),
            KeyCode::Char('k' | 'p') if ctrl => Some(-1),
            KeyCode::Down if bare => Some(1),
            KeyCode::Char('j') if bare => Some(1),
            KeyCode::Char('j' | 'n') if ctrl => Some(1),
            _ => None,
        };
        if let Some(delta) = moved {
            self.move_notification_selection(|selected, last, _| {
                if delta < 0 {
                    selected.saturating_sub(1)
                } else {
                    (selected + 1).min(last)
                }
            });
            outcome.repaint = true;
            return;
        }
        match code {
            KeyCode::Char('u') if ctrl => {
                self.move_notification_selection(|selected, _, visible| {
                    selected.saturating_sub(half(visible))
                });
            }
            KeyCode::Char('d') if ctrl => {
                self.move_notification_selection(|selected, last, visible| {
                    (selected + half(visible)).min(last)
                });
            }
            KeyCode::Home if bare => self.move_notification_selection(|_, _, _| 0),
            KeyCode::End if bare => self.move_notification_selection(|_, last, _| last),
            _ => return,
        }
        outcome.repaint = true;
    }

    /// Mouse while the center is open. Every event stops here; unlike the
    /// todo panel, a press inside the panel on no row, heading or button
    /// closes it.
    pub(super) fn route_notification_center_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        let point = (mouse.column, mouse.row);
        let Some(layout) = self.hits.notification_center.clone() else {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.overlay = None;
                outcome.repaint = true;
            }
            return;
        };
        match mouse.kind {
            MouseEventKind::Moved => {
                let row = layout.row_at(mouse.column, mouse.row);
                let hovered = layout
                    .buttons
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                    .map(|(_, button)| *button);
                if let Some(center) = self.notification_center_mut() {
                    if let Some(row) = row {
                        outcome.repaint |= center.selected != row;
                        center.selected = row;
                        // What is drawn stays put under the pointer.
                        center.scroll = layout.start;
                    }
                    outcome.repaint |= center.hovered_button != hovered;
                    center.hovered_button = hovered;
                }
            }
            MouseEventKind::ScrollUp => {
                self.move_notification_selection(|selected, _, _| selected.saturating_sub(1));
                outcome.repaint = true;
            }
            MouseEventKind::ScrollDown => {
                self.move_notification_selection(|selected, last, _| (selected + 1).min(last));
                outcome.repaint = true;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(index) = layout.row_at(mouse.column, mouse.row) {
                    if let Some(center) = self.notification_center_mut() {
                        center.selected = index;
                    }
                    self.apply_notification_action(CenterAction::Activate, outcome);
                    return;
                }
                if let Some((_, button)) = layout
                    .buttons
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                {
                    let action = match button {
                        NotificationButton::MarkRead => CenterAction::MarkAllRead,
                        NotificationButton::Clear => CenterAction::Clear,
                        NotificationButton::Close => CenterAction::Close,
                    };
                    self.apply_notification_action(action, outcome);
                    return;
                }
                let on_heading = !layout.rows.is_empty() && super::contains(layout.list, point);
                if on_heading || layout.footer_row.is_some_and(|row| mouse.row == row.y) {
                    return;
                }
                self.overlay = None;
                outcome.repaint = true;
            }
            _ => {}
        }
    }
}
