use super::super::move_picker::{render_scrollbar, reveal_scroll};
use super::super::sidebar_chrome::Counted;
use super::super::superspaces::group::{
    Accept, Field, GroupForm, GroupFormHits, GroupOverlay, Offer, Row,
};
use super::*;
use crate::protocol::CursorState;
use crate::ui::text::truncate_end;
use ratatui::widgets::{Paragraph, Widget, Wrap};

const SIZE: (u16, u16) = (68, 22);
const REMOVE_SIZE: (u16, u16) = (64, 7);
/// Title, blank, the search with its label, three rows, the name with its label, what
/// it holds, buttons.
const LEAST_ROWS: u16 = 11;
const TICKED: &str = "✔";
const OPEN: &str = "☐";

pub(super) fn render(b: &mut Buffer, overlay: &GroupOverlay, p: &Palette) -> Option<OverlayRender> {
    match overlay {
        GroupOverlay::Form(form) => render_form(b, form, p),
        GroupOverlay::Remove { name, wrong } => render_remove(b, name, wrong.as_deref(), p),
    }
}

fn render_form(b: &mut Buffer, form: &GroupForm, p: &Palette) -> Option<OverlayRender> {
    let popup = popup(b.area, SIZE.0, SIZE.1)?;
    let inner = panel(b, popup, p.accent, p.panel_bg)?;
    let base = Style::default().bg(p.panel_bg);
    if inner.height < LEAST_ROWS || inner.width < 24 {
        let text = " make the window larger to make a group";
        put_text(b, inner.x, inner.y, inner.width, text, base.fg(p.yellow));
        return Some(OverlayRender {
            area: popup,
            ..OverlayRender::default()
        });
    }
    let row = |y: u16| Rect::new(inner.x, y, inner.width, 1);
    let dim = base.fg(p.overlay0);
    let title = match &form.of {
        Some(name) => format!("change group {name}"),
        None => "new group".to_owned(),
    };
    let title = truncate_end(&title, usize::from(inner.width - 2));
    render_modal_header(b, row(inner.y), title.as_ref(), p);

    // What is over goes to the rows, the blank ones and a second line at the bottom.
    let spare = inner.height - LEAST_ROWS;
    let blank = u16::from(spare > 2);
    let note_rows = 1 + u16::from(spare > 3);
    let list_rows = 3 + spare - 2 * blank - (note_rows - 1);
    let mut y = inner.y + 2;
    let mut hits = GroupFormHits {
        search: Rect::new(inner.x, y, inner.width, 2),
        ..GroupFormHits::default()
    };
    put_text(b, inner.x, y, inner.width, " folders", dim);
    if form.ticks() > 0 {
        put_right_text(b, inner, y, &format!("{} ticked ", form.ticks()), dim);
    }
    let search = field(
        b,
        row(y + 1),
        &form.search,
        "search, or type one: ~/dev/site",
        p,
    );
    y += 2;
    let list = Rect::new(inner.x, y, inner.width, list_rows);
    rows(b, list, form, p, &mut hits);
    y += list_rows + blank;
    put_text(b, inner.x, y, inner.width, " name", dim);
    hits.name = Rect::new(inner.x, y, inner.width, 2);
    let placeholder = form.default_name();
    let placeholder = placeholder
        .as_deref()
        .unwrap_or("the name of the first folder");
    let name = field(b, row(y + 1), &form.name, placeholder, p);
    y += 2 + blank;
    let (text, color) = match &form.wrong {
        Some(wrong) => (wrong.clone(), p.red),
        None => (what_it_holds(form), p.overlay0),
    };
    let note = Rect::new(inner.x + 1, y, inner.width - 2, note_rows);
    paragraph(b, note, &text, base.fg(color));

    let label = match form.accept() {
        Accept::Tick => "tick",
        Accept::Next => "next",
        Accept::Save if form.of.is_some() => "save",
        Accept::Save => "add",
    };
    let buttons = [
        ModalButton::primary("↵", label, p.accent),
        ModalButton::secondary("esc", "cancel"),
    ];
    let rects = render_button_row(b, inner, &buttons, BUTTON_GAP, inner.height - 1, p);
    Some(OverlayRender {
        area: popup,
        primary: rects.first().copied().unwrap_or_default(),
        cancel: rects.get(1).copied().unwrap_or_default(),
        group_form: hits,
        cursor: match form.focus {
            Field::Folders => search,
            Field::Name => name,
        },
        ..OverlayRender::default()
    })
}

fn field(
    b: &mut Buffer,
    row: Rect,
    editor: &TextEditor,
    placeholder: &str,
    p: &Palette,
) -> Option<CursorState> {
    let style = Style::default().fg(p.text).bg(p.surface0);
    b.set_style(row, style);
    let text = Rect::new(row.x + 1, row.y, row.width - 1, 1);
    let cursor = text_editor::render(b, text, editor, style);
    if editor.is_empty() {
        let style = style.fg(p.overlay0);
        put_text(b, text.x, text.y, text.width, placeholder, style);
    }
    cursor
}

fn rows(b: &mut Buffer, list: Rect, form: &GroupForm, p: &Palette, hits: &mut GroupFormHits) {
    let rows = form.rows();
    let visible = usize::from(list.height);
    let at = form.at(&rows);
    let start = reveal_scroll(form.scroll, at, visible, rows.len());
    let width = list.width - u16::from(rows.len() > visible);
    let typed = form.typed().unwrap_or_default();
    let typed = Offer::typed(typed);
    hits.start = start;
    for (place, row) in rows.iter().enumerate().skip(start).take(visible) {
        let rect = Rect::new(list.x, list.y + (place - start) as u16, width, 1);
        let bar = form.focus == Field::Folders && place == at;
        let (offer, mark) = match row {
            Row::Offer(at) if form.is_ticked(&form.offers[*at]) => (&form.offers[*at], TICKED),
            Row::Offer(at) => (&form.offers[*at], OPEN),
            Row::Typed => (&typed, "+"),
        };
        let style = |color| {
            if bar {
                Style::default()
                    .fg(p.accent_foreground())
                    .bg(p.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(color).bg(p.panel_bg)
            }
        };
        b.set_style(rect, style(p.text));
        let mark_color = if mark == OPEN { p.text } else { p.green };
        put_text(b, rect.x + 1, rect.y, 1, mark, style(mark_color));
        let count = match row {
            Row::Offer(_) => format!(" {}", Counted::Agents.label(offer.agents)),
            Row::Typed => String::new(),
        };
        let mut room = Rect::new(rect.x + 3, rect.y, rect.width - 4, 1);
        // The machines go before a path is cut.
        let on = offer.on.join(", ");
        let whole = display_width(&offer.title) + display_width(&count);
        if !on.is_empty() && whole + 2 + display_width(&on) <= room.width {
            put_right_text(b, room, room.y, &on, style(p.overlay0));
            room.width -= display_width(&on) + 2;
        }
        let title = room.width.saturating_sub(display_width(&count));
        let title = truncate_end(&offer.title, usize::from(title));
        let text = format!("{title}{count}");
        put_text(b, room.x, room.y, room.width, &text, style(p.text));
        hits.rows.push((rect, *row));
    }
    if rows.is_empty() {
        let text = if form.search.trim().is_empty() {
            "no agent works in a folder now. Type one: ~/dev/site"
        } else {
            "no match"
        };
        let dim = Style::default().fg(p.overlay0).bg(p.panel_bg);
        put_text(b, list.x + 1, list.y, list.width - 1, text, dim);
    }
    render_scrollbar(b, list, start, rows.len(), p);
}

/// Says what the group would show now, or how to begin.
fn what_it_holds(form: &GroupForm) -> String {
    if form.ticks() == 0 {
        return "Space ticks a row. Or type a part of its name, then Enter.".to_owned();
    }
    let agents = form.held.iter().map(|(_, agents)| agents).sum::<usize>();
    let machines = form.held.iter().map(|(machine, _)| machine.as_str());
    let machines = machines.collect::<Vec<_>>();
    match agents {
        0 => "No agent works there now. New ones join by themselves.".to_owned(),
        1 => format!("holds 1 agent now, on {}", machines.join(", ")),
        agents => format!("holds {agents} agents now, on {}", machines.join(", ")),
    }
}

fn render_remove(
    b: &mut Buffer,
    name: &str,
    wrong: Option<&str>,
    p: &Palette,
) -> Option<OverlayRender> {
    let popup = popup(b.area, REMOVE_SIZE.0, REMOVE_SIZE.1)?;
    let inner = panel(b, popup, p.red, p.panel_bg)?;
    let base = Style::default().bg(p.panel_bg);
    if inner.height < 4 || inner.width < 20 {
        return Some(OverlayRender {
            area: popup,
            ..OverlayRender::default()
        });
    }
    let text = truncate_end(name, usize::from(inner.width.saturating_sub(16)));
    let title = format!(" remove group {text}?");
    let bold = base.fg(p.red).add_modifier(Modifier::BOLD);
    put_text(b, inner.x, inner.y, inner.width, &title, bold);
    let (text, color) = match wrong {
        Some(wrong) => (wrong, p.red),
        None => ("Only its line goes. Its agents and spaces stay.", p.text),
    };
    let area = Rect::new(inner.x + 1, inner.y + 1, inner.width - 2, inner.height - 3);
    paragraph(b, area, text, base.fg(color));
    let buttons = [
        ModalButton::primary("↵", "remove", p.red),
        ModalButton::secondary("esc", "cancel"),
    ];
    let rects = render_button_row(b, inner, &buttons, BUTTON_GAP, inner.height - 1, p);
    Some(OverlayRender {
        area: popup,
        primary: rects.first().copied().unwrap_or_default(),
        cancel: rects.get(1).copied().unwrap_or_default(),
        ..OverlayRender::default()
    })
}

fn paragraph(b: &mut Buffer, area: Rect, text: &str, style: Style) {
    let text = Paragraph::new(text).style(style).wrap(Wrap { trim: false });
    Widget::render(text, area, b);
}
