use super::color_top_bar::SpaceLook;
use super::*;
use ratatui::style::Color;

const TAB_SCROLL_BUTTON_WIDTH: u16 = 3;
const MIN_TAB_STRIP_WIDTH: u16 =
    MIN_TAB_WIDTH + NEW_TAB_WIDTH + TAB_SCROLL_BUTTON_WIDTH.saturating_mul(2);

/// The notification the tab bar shows and the spaces of the machine that sent
/// it, which need not be the one the bar belongs to.
pub(in crate::client::shell) struct TabBarNotification<'a> {
    pub(in crate::client::shell) notification: &'a ClientVisibleNotification,
    pub(in crate::client::shell) snapshot: Option<&'a ClientShellSnapshot>,
    /// It stays until it is read, also in a bar without a `notification` entry.
    pub(in crate::client::shell) kept: bool,
}

pub(crate) fn render_tab_bar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    tab_scroll: &mut usize,
    reveal_focused_tab: &mut bool,
    tab_drag_insert_index: Option<usize>,
    notification: Option<TabBarNotification<'_>>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    // `ui.bar_style = "color"`: coloured text on the bar instead of fills.
    let color = config.bar_style == crate::config::BarStyleConfig::Color;
    let slot = snapshot
        .resource_facts
        .as_ref()
        .is_some_and(|facts| facts.tab_bar_notification.is_some());
    let kept = notification
        .as_ref()
        .filter(|shown| shown.kept && !slot)
        .map(|shown| {
            super::note_chip::pill(
                &shown.notification.event,
                shown.snapshot,
                palette,
                palette.panel_bg,
                color,
                NOTIFICATION_CHIP_MAX_WIDTH.min(usize::from(area.width / 3)),
            )
        });
    let chip = notification.map(|shown| {
        if color {
            NotificationChip::Coloured(super::color_top_bar::notification_chip(
                &shown.notification.event,
                shown.snapshot,
                palette,
            ))
        } else {
            NotificationChip::filled(&shown, palette)
        }
    });
    let space = color
        .then(|| {
            let workspace_id = snapshot.focused_workspace_id.as_deref()?;
            SpaceLook::find(snapshot, workspace_id)
        })
        .flatten();
    let block = StatusBlock::new(snapshot, chip);
    buffer.set_style(area, Style::default().bg(palette.panel_bg));
    let mut area = super::tab_indicators::paint_bar(buffer, area, snapshot, config, hits);
    if let Some(spans) = kept {
        let line = ratatui::text::Line::from(spans);
        hits.notification_chip = super::tab_indicators::paint_trailing(buffer, &mut area, &line);
    }
    let tabs = snapshot
        .tabs
        .iter()
        .filter(|tab| Some(tab.workspace_id.as_str()) == snapshot.focused_workspace_id.as_deref())
        .collect::<Vec<_>>();
    let desired_widths = tabs
        .iter()
        .map(|tab| {
            let width = display_width(&tab_label(tab, space.as_ref()));
            if color {
                width.saturating_add(2)
            } else {
                width.saturating_add(4).max(MIN_TAB_WIDTH)
            }
        })
        .collect::<Vec<_>>();
    let content = tab_bar_content_area(&block, area);
    let mouse_chrome = config.mouse_capture;
    let new_tab_width = if mouse_chrome { NEW_TAB_WIDTH } else { 0 };
    let desired_total = desired_widths
        .iter()
        .copied()
        .fold(0_u16, u16::saturating_add)
        .saturating_add(tabs.len().saturating_sub(1).min(u16::MAX as usize) as u16)
        .saturating_add(new_tab_width);
    let overflow =
        desired_total > content.width && (!mouse_chrome || content.width >= MIN_TAB_STRIP_WIDTH);
    let available = if overflow && mouse_chrome {
        content
            .width
            .saturating_sub(NEW_TAB_WIDTH)
            .saturating_sub(TAB_SCROLL_BUTTON_WIDTH.saturating_mul(2))
    } else {
        content.width.saturating_sub(new_tab_width)
    };
    let max_scroll = max_tab_scroll(&desired_widths, available);
    if !overflow {
        *tab_scroll = 0;
    } else if *reveal_focused_tab {
        if let Some(focused) = tabs.iter().position(|tab| tab.focused) {
            *tab_scroll = centered_tab_scroll(focused, &desired_widths, available).min(max_scroll);
        }
    } else {
        *tab_scroll = (*tab_scroll).min(max_scroll);
    }
    *reveal_focused_tab = false;

    let mut x = content.x;
    let tab_right = if overflow && mouse_chrome {
        hits.tab_scroll_left = Rect::new(
            content.x,
            content.y,
            TAB_SCROLL_BUTTON_WIDTH.min(content.width),
            1,
        );
        put_text(
            buffer,
            hits.tab_scroll_left.x,
            content.y,
            hits.tab_scroll_left.width,
            " < ",
            Style::default()
                .fg(if *tab_scroll > 0 {
                    palette.overlay1
                } else {
                    palette.overlay0
                })
                .bg(palette.surface0),
        );
        x = hits.tab_scroll_left.right();
        content
            .right()
            .saturating_sub(NEW_TAB_WIDTH + TAB_SCROLL_BUTTON_WIDTH)
    } else {
        content.right().saturating_sub(new_tab_width)
    };

    let mut first_visible = None;
    let mut last_visible = None;
    for (index, tab) in tabs.iter().enumerate().skip(*tab_scroll) {
        let name = tab_label(tab, space.as_ref());
        let desired = desired_widths[index];
        let remaining = tab_right.saturating_sub(x);
        let width = desired.min(remaining);
        if width == 0 {
            break;
        }
        let rect = Rect::new(x, area.y, width, 1);
        let style = if color {
            let base = Style::default().bg(palette.panel_bg);
            if tab.focused {
                let own = space.as_ref().and_then(|space| space.colour);
                base.fg(own.unwrap_or(palette.accent))
                    .add_modifier(Modifier::BOLD)
            } else {
                base.fg(palette.overlay0)
            }
        } else if tab.focused {
            let base = Style::default()
                .fg(palette.accent_foreground())
                .bg(palette.accent);
            if tab.custom_label {
                base.add_modifier(Modifier::BOLD)
            } else {
                base
            }
        } else if tab.custom_label {
            Style::default().fg(palette.overlay1).bg(palette.surface0)
        } else {
            Style::default().fg(palette.overlay0).bg(palette.surface0)
        };
        let padding = width.saturating_sub(display_width(&name));
        // A coloured tab keeps its first blank when it is cut, so the `…` of a
        // scrolled strip never covers its icon.
        let left = if color { 1 } else { padding / 2 };
        let text = format!(
            "{empty:left$}{name}{empty:right_padding$}",
            empty = "",
            left = left as usize,
            right_padding = padding.saturating_sub(left) as usize,
        );
        put_text(buffer, rect.x, rect.y, rect.width, &text, style);
        hits.tabs.push((rect, tab.tab_id.clone()));
        first_visible.get_or_insert(index);
        last_visible = Some(index);
        x = x.saturating_add(width + 1);
        if width < desired {
            break;
        }
    }

    if overflow && mouse_chrome {
        hits.tab_scroll_right = Rect::new(tab_right, area.y, TAB_SCROLL_BUTTON_WIDTH, 1);
        let can_scroll_right = *tab_scroll < max_scroll;
        put_text(
            buffer,
            hits.tab_scroll_right.x,
            area.y,
            hits.tab_scroll_right.width,
            " > ",
            Style::default()
                .fg(if can_scroll_right {
                    palette.overlay1
                } else {
                    palette.overlay0
                })
                .bg(palette.surface0),
        );
        hits.new_tab = Rect::new(
            hits.tab_scroll_right.right(),
            area.y,
            content
                .right()
                .saturating_sub(hits.tab_scroll_right.right())
                .min(NEW_TAB_WIDTH),
            1,
        );
    } else if mouse_chrome {
        hits.new_tab = Rect::new(
            x.min(content.right()),
            area.y,
            content.right().saturating_sub(x).min(NEW_TAB_WIDTH),
            1,
        );
    }
    if mouse_chrome {
        put_text(
            buffer,
            hits.new_tab.x,
            area.y,
            hits.new_tab.width,
            " + ",
            if color {
                Style::default()
                    .fg(palette.green)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.overlay1).bg(palette.panel_bg)
            },
        );
    }

    if first_visible.is_some_and(|index| index > 0) {
        let ellipsis_x = if hits.tab_scroll_left.width > 0 {
            hits.tab_scroll_left.right()
        } else {
            content.x
        };
        put_text(
            buffer,
            ellipsis_x,
            area.y,
            u16::from(ellipsis_x < content.right()),
            "…",
            Style::default().fg(palette.overlay0),
        );
    }
    if last_visible.is_some_and(|index| index + 1 < tabs.len()) {
        let ellipsis_x = if hits.tab_scroll_right.width > 0 {
            hits.tab_scroll_right.x.saturating_sub(1)
        } else {
            content.right().saturating_sub(1)
        };
        put_text(
            buffer,
            ellipsis_x,
            area.y,
            u16::from(ellipsis_x >= content.x && ellipsis_x < content.right()),
            "…",
            Style::default().fg(palette.overlay0),
        );
    }

    if let Some(insert_index) = tab_drag_insert_index {
        if let Some(indicator_x) = tab_drop_indicator_x(hits, &tabs, insert_index) {
            put_text(
                buffer,
                indicator_x.min(content.right().saturating_sub(1)),
                area.y,
                1,
                "│",
                Style::default().fg(palette.accent),
            );
        }
    }
    render_tab_bar_status(buffer, area, &block, palette, hits);
}

/// A piece of the status block, left to right. Geometry only: the colours
/// are chosen when drawing, so the width never depends on the palette.
#[derive(Debug, PartialEq, Eq)]
enum StatusPart {
    Segment {
        index: usize,
        text: String,
    },
    /// The separator between two segments, or an arrow at an end of the block
    /// (`prev` or `next` is `None`).
    Separator {
        prev: Option<usize>,
        next: Option<usize>,
    },
    /// `chip` look (fork issue 508): the arrow into the chip, in the chip's
    /// colour over whatever came before.
    ChipOpen {
        index: usize,
    },
    /// The chip itself, the icon on the entry's colour.
    ChipIcon {
        index: usize,
        text: String,
    },
    /// The arrow from the chip into the value area, in the area's colour.
    ChipNotch {
        index: usize,
    },
    /// The value on the neutral area.
    ChipValue {
        index: usize,
        text: String,
    },
    /// The notification as coloured text (`ui.bar_style = "color"`).
    Notification {
        index: usize,
    },
}

/// The glyph of the chip look's arrow and notch: a left-pointing wedge, as
/// in the user's tmux line.
const CHIP_ARROW: &str = "\u{e0b2}";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArrowDirection {
    Left,
    Right,
}

/// The separator is a Powerline arrow when it holds a glyph of U+E0B0..=U+E0BF.
fn arrow_direction(separator: &str) -> Option<ArrowDirection> {
    separator.chars().find_map(|character| {
        let code = character as u32;
        if !(0xE0B0..=0xE0BF).contains(&code) {
            return None;
        }
        // E0B2/E0B3, E0B6/E0B7, E0BA/E0BB, E0BE/E0BF point left.
        Some(
            if matches!(
                code,
                0xE0B2 | 0xE0B3 | 0xE0B6 | 0xE0B7 | 0xE0BA | 0xE0BB | 0xE0BE | 0xE0BF
            ) {
                ArrowDirection::Left
            } else {
                ArrowDirection::Right
            },
        )
    })
}

/// The visible notification as the tab bar's `notification` entry draws it
/// (fork issue 509).
enum NotificationChip {
    /// The one-line text and the colour of its dot, which is also its fill.
    Filled { value: String, colour: Color },
    /// Coloured text on the bar (`ui.bar_style = "color"`).
    Coloured(super::color_top_bar::ColourChip),
}

/// The longest value the notification chip shows, in cells.
pub(in crate::client::shell) const NOTIFICATION_CHIP_MAX_WIDTH: usize = 40;

impl NotificationChip {
    fn filled(shown: &TabBarNotification<'_>, palette: &Palette) -> Self {
        let event = &shown.notification.event;
        Self::Filled {
            value: crate::ui::text::truncate_end(
                &notification_text(event),
                NOTIFICATION_CHIP_MAX_WIDTH,
            ),
            colour: super::note_chip::fill(event, shown.snapshot, palette),
        }
    }
}

/// A notification on one line: its title and the first line of its body.
pub(in crate::client::shell) fn notification_text(event: &SemanticNotification) -> String {
    let mut text = event.title.lines().next().unwrap_or_default().to_owned();
    if let Some(body) = event
        .body
        .as_deref()
        .and_then(|body| body.lines().find(|line| !line.trim().is_empty()))
    {
        text.push_str(" · ");
        text.push_str(body.trim());
    }
    text
}

/// How the merged notification is drawn.
enum NotificationLook {
    /// An entry like the others, filled with this colour.
    Filled(Color),
    /// This text, on the bar.
    Coloured(ratatui::text::Line<'static>),
}

/// The status block's data: the snapshot's segments with the visible
/// notification merged in at its slot. Old servers and plain bars have no
/// slot, so nothing is merged.
struct StatusBlock {
    segments: Vec<crate::protocol::ClientShellTabStatusSegment>,
    /// One style per segment; `None` when the endpoint sent none that fit.
    styles: Option<Vec<crate::protocol::ClientTabBarStyle>>,
    separator: String,
    /// The `chip` look and its value area colours (fork issue 508); the
    /// colours are `None` when the client cannot read them.
    chip: Option<(Option<Color>, Option<Color>)>,
    /// The notification segment and how it is drawn.
    notification: Option<(usize, NotificationLook)>,
}

impl StatusBlock {
    fn new(snapshot: &ClientShellSnapshot, notification: Option<NotificationChip>) -> Self {
        let facts = snapshot.resource_facts.as_ref();
        let parse =
            |value: &Option<String>| value.as_deref().and_then(crate::config::try_parse_color);
        let chip = facts
            .and_then(|facts| facts.tab_bar_look.as_ref())
            .filter(|look| look.look == "chip")
            .map(|look| (parse(&look.value_bg), parse(&look.value_fg)));
        let mut segments = snapshot.tab_bar_right.clone();
        let mut styles = facts
            .and_then(|facts| facts.tab_bar_styles.clone())
            .filter(|styles| styles.len() == segments.len());
        let mut merged = None;
        if let (Some(notification), Some(slot)) = (
            notification,
            facts.and_then(|facts| facts.tab_bar_notification.as_ref()),
        ) {
            let position = slot.position.min(segments.len());
            let mut style = slot.style.clone();
            let (text, look) = match notification {
                NotificationChip::Filled { value, colour } => {
                    // The chip look holds the icon on the colour: a dot unless the entry has
                    // its own.
                    let icon = style
                        .icon
                        .clone()
                        .or_else(|| chip.is_some().then(|| "●".to_owned()));
                    let text = match icon.as_deref() {
                        Some(icon) => format!("{icon}  {value}"),
                        None => value,
                    };
                    style.icon = icon.filter(|_| chip.is_some());
                    style.value_fg = style.value_fg.filter(|_| chip.is_some());
                    (text, NotificationLook::Filled(colour))
                }
                // No fill and no colours of the entry's: only its icon replaces the bell.
                NotificationChip::Coloured(value) => {
                    let line = value.line(style.icon.as_deref());
                    style = Default::default();
                    (String::new(), NotificationLook::Coloured(line))
                }
            };
            let mut all = styles.unwrap_or_else(|| vec![Default::default(); segments.len()]);
            all.insert(position, style);
            styles = Some(all);
            segments.insert(
                position,
                crate::protocol::ClientShellTabStatusSegment {
                    text,
                    accent: false,
                },
            );
            merged = Some((position, look));
        }
        Self {
            segments,
            styles,
            separator: snapshot.tab_bar_right_separator.clone(),
            chip,
            notification: merged,
        }
    }
}

/// Segment colours the endpoint sent (fork issue 502); none when absent or
/// when the count does not match the segments. The notification's fill is
/// its dot colour unless the entry names one.
fn segment_colours(block: &StatusBlock, index: usize) -> (Option<Color>, Option<Color>) {
    let Some(style) = block.styles.as_ref().and_then(|styles| styles.get(index)) else {
        return (None, None);
    };
    let parse = |value: &Option<String>| value.as_deref().and_then(crate::config::try_parse_color);
    let (fg, mut bg) = (parse(&style.fg), parse(&style.bg));
    if let Some((slot, NotificationLook::Filled(colour))) = &block.notification {
        if *slot == index {
            bg = bg.or(Some(*colour));
        }
    }
    (fg, bg)
}

/// The notification's coloured text, when segment `index` is one.
fn coloured_notification(
    block: &StatusBlock,
    index: usize,
) -> Option<&ratatui::text::Line<'static>> {
    match &block.notification {
        Some((slot, NotificationLook::Coloured(line))) if *slot == index => Some(line),
        _ => None,
    }
}

/// The `chip` look and its value area colours, when the endpoint asked for it
/// (fork issue 508). The colours are `None` when the client cannot read them.
fn chip_look(block: &StatusBlock) -> Option<(Option<Color>, Option<Color>)> {
    block.chip
}

/// The style the endpoint sent for segment `index`, if the list fits.
fn segment_style_of(
    block: &StatusBlock,
    index: usize,
) -> Option<&crate::protocol::ClientTabBarStyle> {
    block.styles.as_ref().and_then(|styles| styles.get(index))
}

/// The chip's icon and the value, split from the folded segment text. An
/// entry without a separate icon is all value.
fn chip_split(block: &StatusBlock, index: usize) -> (Option<&str>, &str) {
    let text = block.segments[index].text.as_str();
    let icon = segment_style_of(block, index).and_then(|style| style.icon.as_deref());
    match icon.and_then(|icon| {
        text.strip_prefix(icon)
            .map(|rest| (icon, rest.trim_start_matches(' ')))
    }) {
        Some((icon, value)) => (Some(icon), value),
        None => (None, text),
    }
}

/// The endpoint asked for an italic value (fork issue 504).
fn segment_italic(block: &StatusBlock, index: usize) -> bool {
    segment_style_of(block, index).is_some_and(|style| style.italic)
}

/// The segments from `first` on, with separators and, for a Powerline arrow
/// beside a coloured pill, an arrow at each end of the block.
fn status_parts(block: &StatusBlock, first: usize) -> Vec<StatusPart> {
    if chip_look(block).is_some() {
        return chip_status_parts(block, first);
    }
    let separator = &block.separator;
    let direction = arrow_direction(separator);
    let count = block.segments.len();
    let mut parts = Vec::new();
    let pill = |index: usize| segment_colours(block, index).1.is_some();
    for index in first..count {
        if index == first {
            if direction == Some(ArrowDirection::Left) && pill(index) {
                parts.push(StatusPart::Separator {
                    prev: None,
                    next: Some(index),
                });
            }
        } else if !separator.is_empty() {
            parts.push(StatusPart::Separator {
                prev: Some(index - 1),
                next: Some(index),
            });
        }
        if coloured_notification(block, index).is_some() {
            parts.push(StatusPart::Notification { index });
            continue;
        }
        let text = &block.segments[index].text;
        parts.push(StatusPart::Segment {
            index,
            text: if pill(index) {
                format!(" {text} ")
            } else {
                text.clone()
            },
        });
        // The last pill also ends in an arrow: facing the bar for a right arrow, and for a
        // left arrow a notch in the same direction as the others (ac, fork issue 503).
        if index + 1 == count && direction.is_some() && pill(index) {
            parts.push(StatusPart::Separator {
                prev: Some(index),
                next: None,
            });
        }
    }
    parts
}

/// The chip look's parts: per entry the arrow into the chip, the chip and the
/// notch when it has an icon, then its value on the neutral area. The
/// separator is not used; the value area's padding spaces the entries.
fn chip_status_parts(block: &StatusBlock, first: usize) -> Vec<StatusPart> {
    let mut parts = Vec::new();
    for index in first..block.segments.len() {
        if coloured_notification(block, index).is_some() {
            parts.push(StatusPart::Notification { index });
            continue;
        }
        let (icon, value) = if block.segments[index].accent {
            (None, block.segments[index].text.as_str())
        } else {
            chip_split(block, index)
        };
        if let Some(icon) = icon {
            parts.push(StatusPart::ChipOpen { index });
            parts.push(StatusPart::ChipIcon {
                index,
                text: format!(" {icon} "),
            });
            parts.push(StatusPart::ChipNotch { index });
        }
        parts.push(StatusPart::ChipValue {
            index,
            text: format!(" {value}  "),
        });
    }
    parts
}

fn line_width(line: &ratatui::text::Line<'_>) -> u16 {
    u16::try_from(line.width()).unwrap_or(u16::MAX)
}

fn status_parts_width(block: &StatusBlock, parts: &[StatusPart]) -> u16 {
    let separator_width = display_width(&block.separator);
    let arrow_width = display_width(CHIP_ARROW);
    parts.iter().fold(0u16, |width, part| {
        width.saturating_add(match part {
            StatusPart::Segment { text, .. }
            | StatusPart::ChipIcon { text, .. }
            | StatusPart::ChipValue { text, .. } => display_width(text),
            StatusPart::Separator { .. } => separator_width,
            StatusPart::ChipOpen { .. } | StatusPart::ChipNotch { .. } => arrow_width,
            StatusPart::Notification { index } => {
                coloured_notification(block, *index).map_or(0, line_width)
            }
        })
    })
}

pub(crate) fn tab_bar_status_width(snapshot: &ClientShellSnapshot) -> u16 {
    let block = StatusBlock::new(snapshot, None);
    status_parts_width(&block, &status_parts(&block, 0))
}

/// Where the status block goes and what it holds. When the whole block would
/// squeeze the tabs below their minimum, the leftmost segments are dropped
/// first, and all of it goes when not even the last one fits.
fn tab_bar_status_layout(block: &StatusBlock, area: Rect) -> Option<(Rect, Vec<StatusPart>)> {
    for first in 0..block.segments.len() {
        let parts = status_parts(block, first);
        let width = status_parts_width(block, &parts);
        if width == 0 {
            continue;
        }
        let reserved = width.saturating_add(1);
        if area.width.saturating_sub(reserved) >= MIN_TAB_STRIP_WIDTH {
            return Some((
                Rect::new(area.right().saturating_sub(width), area.y, width, 1),
                parts,
            ));
        }
    }
    None
}

fn tab_bar_content_area(block: &StatusBlock, area: Rect) -> Rect {
    let reserved = tab_bar_status_layout(block, area)
        .map(|(status, _)| status.width.saturating_add(1))
        .unwrap_or(0);
    Rect {
        width: area.width.saturating_sub(reserved),
        ..area
    }
}

/// Text colour that reads on `background`.
fn contrasting_foreground(background: Color, palette: &Palette) -> Color {
    match background {
        Color::Rgb(r, g, b) => {
            let luma = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
            if luma > 140 {
                Color::Black
            } else {
                Color::White
            }
        }
        _ => palette.accent_foreground(),
    }
}

fn render_tab_bar_status(
    buffer: &mut Buffer,
    area: Rect,
    block: &StatusBlock,
    palette: &Palette,
    hits: &mut ShellHitMap,
) {
    let Some((status, parts)) = tab_bar_status_layout(block, area) else {
        return;
    };
    hits.status_entries = status;
    // Where the notification chip ended up: the click target of the toast it replaces.
    let slot = block.notification.as_ref().map(|(index, _)| *index);
    let mut chip_span: Option<(u16, u16)> = None;
    let separator = &block.separator;
    let separator_width = display_width(separator);
    let direction = arrow_direction(separator);
    // What an edge of the block is painted on: the segment's own fill, or the bar.
    let fill = |index: Option<usize>| -> Color {
        let Some(index) = index else {
            return palette.panel_bg;
        };
        match segment_colours(block, index).1 {
            Some(color) => color,
            None if block.segments[index].accent => palette.accent,
            None => palette.panel_bg,
        }
    };
    let chip = chip_look(block);
    let value_bg = chip.and_then(|(bg, _)| bg).unwrap_or(palette.panel_bg);
    let value_fg_default = chip.and_then(|(_, fg)| fg).unwrap_or(palette.overlay1);
    // The chip's colour: the entry's `bg`, the accent without one.
    let chip_colour = |index: usize| segment_colours(block, index).1.unwrap_or(palette.accent);
    // What the part drawn last ended on, so an arrow into a chip sits on it.
    let mut last_bg = palette.panel_bg;
    let mut x = status.x;
    for part in &parts {
        let part_start = x;
        match part {
            StatusPart::ChipOpen { index } => {
                let style = Style::default().fg(chip_colour(*index)).bg(last_bg);
                let width = display_width(CHIP_ARROW);
                put_text(buffer, x, area.y, width, CHIP_ARROW, style);
                x = x.saturating_add(width);
                last_bg = chip_colour(*index);
            }
            StatusPart::ChipIcon { index, text } => {
                let colour = chip_colour(*index);
                let fg = segment_colours(block, *index)
                    .0
                    .unwrap_or_else(|| contrasting_foreground(colour, palette));
                let width = display_width(text);
                put_text(
                    buffer,
                    x,
                    area.y,
                    width,
                    text,
                    Style::default().fg(fg).bg(colour),
                );
                x = x.saturating_add(width);
            }
            StatusPart::ChipNotch { index } => {
                let style = Style::default().fg(value_bg).bg(chip_colour(*index));
                let width = display_width(CHIP_ARROW);
                put_text(buffer, x, area.y, width, CHIP_ARROW, style);
                x = x.saturating_add(width);
                last_bg = value_bg;
            }
            StatusPart::ChipValue { index, text } => {
                let segment = &block.segments[*index];
                let own_fg = segment_style_of(block, *index)
                    .and_then(|style| style.value_fg.as_deref())
                    .and_then(crate::config::try_parse_color);
                let mut style = if segment.accent {
                    last_bg = palette.accent;
                    Style::default()
                        .fg(palette.accent_foreground())
                        .bg(palette.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    last_bg = value_bg;
                    Style::default()
                        .fg(own_fg.unwrap_or(value_fg_default))
                        .bg(value_bg)
                };
                if segment_italic(block, *index) {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                let width = display_width(text);
                put_text(buffer, x, area.y, width, text, style);
                x = x.saturating_add(width);
            }
            StatusPart::Notification { index } => {
                if let Some(line) = coloured_notification(block, *index) {
                    let width = line_width(line);
                    buffer.set_line(x, area.y, line, width);
                    x = x.saturating_add(width);
                }
                last_bg = palette.panel_bg;
            }
            StatusPart::Separator { prev, next } => {
                let (left, right) = (fill(*prev), fill(*next));
                let style = match direction {
                    Some(ArrowDirection::Left) if left != right => {
                        Style::default().fg(right).bg(left)
                    }
                    Some(ArrowDirection::Right) if left != right => {
                        Style::default().fg(left).bg(right)
                    }
                    _ => Style::default().fg(palette.overlay0).bg(palette.panel_bg),
                };
                put_text(buffer, x, area.y, separator_width, separator, style);
                x = x.saturating_add(separator_width);
            }
            StatusPart::Segment { index, text } => {
                let segment = &block.segments[*index];
                let (fg, bg) = segment_colours(block, *index);
                let mut style = if let Some(bg) = bg {
                    Style::default()
                        .fg(fg.unwrap_or_else(|| contrasting_foreground(bg, palette)))
                        .bg(bg)
                } else if segment.accent {
                    Style::default()
                        .fg(fg.unwrap_or_else(|| palette.accent_foreground()))
                        .bg(palette.accent)
                } else {
                    Style::default()
                        .fg(fg.unwrap_or(palette.overlay1))
                        .bg(palette.panel_bg)
                };
                if segment.accent {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if segment_italic(block, *index) {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                let width = display_width(text);
                put_text(buffer, x, area.y, width, text, style);
                x = x.saturating_add(width);
            }
        }
        let own = match part {
            StatusPart::Segment { index, .. }
            | StatusPart::ChipOpen { index }
            | StatusPart::ChipIcon { index, .. }
            | StatusPart::ChipNotch { index }
            | StatusPart::ChipValue { index, .. }
            | StatusPart::Notification { index } => Some(*index),
            StatusPart::Separator { .. } => None,
        };
        if own.is_some() && own == slot {
            let first = chip_span.map_or(part_start, |(first, _)| first);
            chip_span = Some((first, x));
        }
    }
    if let Some((first, end)) = chip_span {
        hits.notification_chip = Rect::new(first, area.y, end.saturating_sub(first), 1);
    }
}

pub(in crate::client::shell) fn tab_drop_indicator_x(
    hits: &ShellHitMap,
    tabs: &[&ClientShellTab],
    insert_index: usize,
) -> Option<u16> {
    let visible = hits
        .tabs
        .iter()
        .filter_map(|(rect, tab_id)| {
            tabs.iter()
                .position(|tab| tab.tab_id == *tab_id)
                .map(|index| (index, *rect))
        })
        .collect::<Vec<_>>();
    let (first_index, first_rect) = *visible.first()?;
    let (last_index, last_rect) = *visible.last()?;
    if insert_index == 0 {
        return Some(if first_index == 0 {
            first_rect.x
        } else {
            hits.tab_scroll_left.right()
        });
    }
    if let Some((_, rect)) = visible.iter().find(|(index, _)| *index == insert_index) {
        return Some(rect.x.saturating_sub(1));
    }
    if insert_index >= tabs.len() {
        return Some(if last_index + 1 >= tabs.len() {
            last_rect.right()
        } else {
            hits.tab_scroll_right.x.saturating_sub(1)
        });
    }
    None
}

pub(in crate::client::shell) fn centered_tab_scroll(
    focused: usize,
    widths: &[u16],
    available: u16,
) -> usize {
    let mut best = focused;
    let mut best_distance = u16::MAX;
    for start in 0..=focused {
        let before = widths
            .iter()
            .copied()
            .enumerate()
            .skip(start)
            .take(focused.saturating_sub(start))
            .fold(0u16, |width, (_, tab)| width.saturating_add(tab + 1));
        if before >= available {
            continue;
        }
        let focused_width = widths[focused].min(available.saturating_sub(before));
        let center = before.saturating_mul(2).saturating_add(focused_width);
        let distance = center.abs_diff(available);
        if distance <= best_distance {
            best_distance = distance;
            best = start;
        }
    }
    best
}

pub(in crate::client::shell) fn max_tab_scroll(widths: &[u16], available: u16) -> usize {
    let Some((&last, preceding)) = widths.split_last() else {
        return 0;
    };
    let mut start = preceding.len();
    let mut used = u32::from(last);
    // Keep the longest fully visible suffix, not merely a sliver of the last tab.
    // An oversized last tab must still be reachable at the start of the strip.
    for width in preceding.iter().rev() {
        let required = used + 1 + u32::from(*width);
        if required > u32::from(available) {
            break;
        }
        used = required;
        start -= 1;
    }
    start
}

/// What a tab reads, which also sets its width. `space` is the space of the
/// tabs with `ui.bar_style = "color"`: a tab without a name of its own then
/// says the space after its number, and the active one starts with its icon.
fn tab_label(tab: &ClientShellTab, space: Option<&SpaceLook<'_>>) -> String {
    let mut label = String::new();
    if let Some(space) = space {
        if tab.focused {
            label.push_str(&space.icon_slot());
        }
        label.push_str(&tab.label);
        if !tab.custom_label {
            label.push(' ');
            label.push_str(space.name);
        }
    } else {
        label.push_str(&tab.label);
    }
    if tab.zoomed {
        label.push_str(" Z");
    }
    label
}

#[cfg(test)]
mod tests {
    use super::max_tab_scroll;

    #[test]
    fn trailing_scroll_limit_accounts_for_full_widths_and_separators() {
        for (widths, available, expected) in [
            (&[][..], 0, 0),
            (&[8, 13][..], 0, 1),
            (&[8, 13][..], 1, 1),
            (&[8, 13][..], 12, 1),
            (&[8, 13][..], 21, 1),
            (&[8, 13][..], 22, 0),
            (&[8, 13][..], 30, 0),
            (&[8, u16::MAX][..], u16::MAX, 1),
        ] {
            assert_eq!(
                max_tab_scroll(widths, available),
                expected,
                "widths={widths:?}, available={available}"
            );
        }
    }
}
