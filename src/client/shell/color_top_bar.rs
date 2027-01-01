//! The top bar's texts with `ui.bar_style = "color"` (fork issue 543): the
//! look of a space, the counters with icons and the notification chip.
use super::*;
use ratatui::style::Color;
use ratatui::text::{Line, Span};

/// Nerd Fonts 3.5.1 glyphs. Each counts as one cell but is drawn wider, so
/// two blanks follow it, as after the icon of a `tab_bar_right` entry.
pub(super) const WORK_ICON: &str = "\u{f00d6}"; // nf-md-briefcase
pub(super) const TODO_ICON: &str = "\u{f0135}"; // nf-md-checkbox_marked_outline
pub(super) const BELL_ICON: &str = "\u{f009a}"; // nf-md-bell

/// A space's name, icon and colour, from the snapshot of its own server.
pub(super) struct SpaceLook<'a> {
    pub(super) name: &'a str,
    icon: Option<&'a str>,
    /// The space's own colour; `None` without one this build knows.
    pub(super) colour: Option<Color>,
}

impl<'a> SpaceLook<'a> {
    /// `None` when the snapshot has no such space.
    pub(super) fn find(snapshot: &'a ClientShellSnapshot, workspace_id: &str) -> Option<Self> {
        let workspace = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)?;
        let colour = snapshot
            .resource_facts
            .as_ref()
            .and_then(|facts| facts.workspace_appearance.as_ref())
            .and_then(|appearance| appearance.get(workspace_id))
            .and_then(|appearance| appearance.color.as_deref())
            .and_then(crate::workspace::appearance::color_rgb)
            .map(|(red, green, blue)| Color::Rgb(red, green, blue));
        Some(Self {
            name: &workspace.label,
            icon: render::sidebar::space_icon(snapshot, workspace_id, false).map(|icon| icon.glyph),
            colour,
        })
    }

    /// The icon and the blanks after it, three cells for an icon of one or
    /// two; nothing for a space without one.
    pub(super) fn icon_slot(&self) -> String {
        self.icon.map_or_else(String::new, |icon| {
            let blanks = 3_u16.saturating_sub(render::display_width(icon)).max(1);
            format!("{icon}{:1$}", "", usize::from(blanks))
        })
    }
}

pub(super) fn capped(count: usize) -> String {
    match count {
        0..=99 => count.to_string(),
        _ => "99+".to_owned(),
    }
}

/// A counter: its icon, and the count unless it is zero.
pub(super) fn count(icon: &str, count: usize) -> String {
    match count {
        0 => format!(" {icon} "),
        _ => format!(" {icon}  {} ", capped(count)),
    }
}

/// The bell: the unread entries that need the person in bold red, then `+ N`
/// for the others, dim. An endpoint that does not count them apart gets its
/// one number in the accent.
pub(super) fn bell(
    summary: &crate::protocol::ClientNotificationSummary,
    palette: &Palette,
    quiet: Color,
) -> Line<'static> {
    let bold = |colour| Style::default().fg(colour).add_modifier(Modifier::BOLD);
    if summary.unread == 0 {
        return Line::styled(count(BELL_ICON, 0), Style::default().fg(quiet));
    }
    let Some(attention) = summary.unread_attention else {
        return Line::styled(count(BELL_ICON, summary.unread), bold(palette.accent));
    };
    let others = summary.unread.saturating_sub(attention);
    let mut spans = Vec::with_capacity(2);
    if attention > 0 {
        spans.push(Span::styled(count(BELL_ICON, attention), bold(palette.red)));
    } else {
        spans.push(Span::styled(
            format!(" {BELL_ICON}  "),
            bold(palette.accent),
        ));
    }
    if others > 0 {
        spans.push(Span::styled(
            format!("+ {} ", capped(others)),
            Style::default().fg(palette.overlay0),
        ));
    }
    Line::from(spans)
}

/// The notification chip as coloured text; [`ColourChip::line`] draws it.
pub(super) struct ColourChip {
    /// The bell, in the kind's colour.
    icon: Style,
    value: Vec<Span<'static>>,
    base: Style,
}

impl ColourChip {
    /// The whole chip, padded by one cell on each side. `icon` is the entry's
    /// own, in place of the bell.
    pub(super) fn line(self, icon: Option<&str>) -> Line<'static> {
        let icon = icon.unwrap_or(BELL_ICON);
        let mut spans = vec![Span::styled(format!(" {icon}  "), self.icon)];
        spans.extend(self.value);
        spans.push(Span::styled(" ", self.base));
        Line::from(spans)
    }
}

/// The chip for `event`: `needs you` or `finished`, the space in its own
/// colour, and what the space does not already say. `snapshot` holds the
/// spaces of the machine that sent it. A space it does not know, and a note
/// that is no agent's change of state, read as in the plain bar.
pub(super) fn notification_chip(
    event: &SemanticNotification,
    snapshot: Option<&ClientShellSnapshot>,
    palette: &Palette,
) -> ColourChip {
    let note = matches!(
        event.kind,
        SemanticNotificationKind::UpdateInstalled | SemanticNotificationKind::Custom
    );
    // A note is the one thing in this bar that is filled.
    let base = if note {
        let fill = note_chip::fill(event, snapshot, palette);
        Style::default().fg(coin_bar::ink_on(fill)).bg(fill)
    } else {
        Style::default().fg(palette.overlay0).bg(palette.panel_bg)
    };
    let bold = |colour| base.fg(colour).add_modifier(Modifier::BOLD);
    let kind = match event.kind {
        SemanticNotificationKind::NeedsAttention => {
            Some(("needs you", " needs attention", palette.red))
        }
        SemanticNotificationKind::Finished => Some(("finished", " finished", palette.green)),
        SemanticNotificationKind::UpdateInstalled | SemanticNotificationKind::Custom => None,
    };
    let icon = kind.map_or(base.add_modifier(Modifier::BOLD), |(_, _, colour)| {
        bold(colour)
    });
    let named = kind.and_then(|(words, ending, colour)| {
        let agent = event.title.strip_suffix(ending)?;
        let space = SpaceLook::find(snapshot?, event.workspace_id.as_deref()?)?;
        Some((words, colour, agent, space))
    });
    let pieces = match named {
        Some((words, colour, agent, space)) => {
            let name = bold(space.colour.unwrap_or(palette.text));
            let mut pieces = vec![
                (format!("{words}  "), bold(colour)),
                (format!("{}{}", space.icon_slot(), space.name), name),
            ];
            if agent != space.name {
                pieces.push((format!(" · {agent}"), base));
            }
            if let Some(tab) = tab_of_context(event.body.as_deref(), space.name) {
                pieces.push((format!(" · {tab}"), base));
            }
            pieces
        }
        None if note => vec![(
            render::notification_text(event),
            base.add_modifier(Modifier::BOLD),
        )],
        None => vec![(render::notification_text(event), base.fg(palette.text))],
    };
    ColourChip {
        icon,
        value: cut(pieces, render::NOTIFICATION_CHIP_MAX_WIDTH),
        base,
    }
}

/// The tab in a notification's body, `space · number · tab`; a space with one
/// tab has none.
fn tab_of_context<'a>(body: Option<&'a str>, space: &str) -> Option<&'a str> {
    let rest = body?
        .lines()
        .next()?
        .strip_prefix(space)?
        .strip_prefix(" · ")?;
    rest.split_once(" · ").map(|(_, tab)| tab)
}

/// The pieces as one text of at most `width` cells, cut at its end with `…`.
pub(super) fn cut(pieces: Vec<(String, Style)>, width: usize) -> Vec<Span<'static>> {
    let whole: String = pieces.iter().map(|(text, _)| text.as_str()).collect();
    let shown = crate::ui::text::truncate_end(&whole, width);
    if shown == whole {
        return pieces
            .into_iter()
            .map(|(text, style)| Span::styled(text, style))
            .collect();
    }
    // What is left of the whole, dealt back to the pieces; the mark takes the
    // style of the piece it cuts.
    let mut left = shown.strip_suffix('…').unwrap_or(&shown);
    let mut spans = Vec::new();
    for (text, style) in pieces {
        if left.len() >= text.len() {
            left = &left[text.len()..];
            spans.push(Span::styled(text, style));
        } else {
            spans.push(Span::styled(format!("{left}…"), style));
            break;
        }
    }
    spans
}
