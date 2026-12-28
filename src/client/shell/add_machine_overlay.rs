use super::super::add_machine::{AddMachineHits, AddMachineOverlay, Field, Note, Stage, Step};
use super::super::move_picker::{render_scrollbar, reveal_scroll};
use super::*;
use crate::remote::{visible_line, PersonNeeded};
use ratatui::widgets::{Paragraph, Widget, Wrap};

const SIZE: (u16, u16) = (68, 20);
/// Title, blank, three fields with their labels, blank, a row for a note, buttons.
const LEAST_ROWS: u16 = 11;
const HOST_ROWS: u16 = 4;

pub(super) fn render(
    b: &mut Buffer,
    form: &AddMachineOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let popup = popup(b.area, SIZE.0, SIZE.1)?;
    let inner = panel(b, popup, p.accent, p.panel_bg)?;
    let base = Style::default().bg(p.panel_bg);
    if inner.height < LEAST_ROWS || inner.width < 20 {
        let text = " make the window larger to add a machine";
        put_text(b, inner.x, inner.y, inner.width, text, base.fg(p.yellow));
        return Some(OverlayRender {
            area: popup,
            ..OverlayRender::default()
        });
    }
    let title = Rect::new(inner.x, inner.y, inner.width, 1);
    render_modal_header(b, title, "add machine", p);
    let (hits, cursor) = match &form.step {
        Step::Fill(note) => fields(b, inner, form, note, p),
        _ => {
            steps(b, inner, &form.step, p);
            Default::default()
        }
    };
    let open_tab = ModalButton::primary("↵", "open a tab", p.accent);
    let cancel = ModalButton::secondary("esc", "cancel");
    let back = ModalButton::secondary("esc", "back");
    let buttons = match &form.step {
        Step::Fill(_) if form.focus == Field::Session => {
            vec![ModalButton::primary("↵", "add", p.accent), cancel]
        }
        Step::Fill(_) => vec![ModalButton::primary("↵", "next", p.accent), cancel],
        Step::Working { stage, .. } => match stage {
            Stage::Connect | Stage::Check => vec![cancel],
            Stage::Save => Vec::new(),
            Stage::Saved => vec![ModalButton::primary("↵", "close", p.accent)],
        },
        Step::Person { opening: None, .. } => vec![open_tab, back],
        Step::Person { .. } => Vec::new(),
        Step::Failed { .. } => vec![ModalButton::primary("↵", "try again", p.accent), back],
    };
    let rects = render_button_row(b, inner, &buttons, BUTTON_GAP, inner.height - 1, p);
    let mut render = OverlayRender {
        area: popup,
        add_machine: hits,
        cursor,
        ..OverlayRender::default()
    };
    for (button, rect) in buttons.iter().zip(rects) {
        match button.fill {
            Some(_) => render.primary = rect,
            None => render.cancel = rect,
        }
    }
    Some(render)
}

fn fields(
    b: &mut Buffer,
    inner: Rect,
    form: &AddMachineOverlay,
    note: &Note,
    p: &Palette,
) -> (AddMachineHits, Option<crate::protocol::CursorState>) {
    let base = Style::default().bg(p.panel_bg);
    let dim = base.fg(p.overlay0);
    let spare = inner.height - LEAST_ROWS;
    let note_rows = 1 + (spare / 2).min(2);
    let host_rows = (spare + 1 - note_rows).min(HOST_ROWS);
    let mut hits = AddMachineHits::default();
    let mut cursor = None;
    let mut y = inner.y + 2;
    for field in Field::ALL {
        let (label, editor) = match field {
            Field::Address => (" address", &form.address),
            Field::Name => (" name", &form.name),
            Field::Session => (" session", &form.session),
        };
        put_text(b, inner.x, y, inner.width, label, dim);
        if field == Field::Address && !form.hosts.is_empty() {
            let count = match form.hosts.len() {
                1 => "1 host in ~/.ssh/config ".to_owned(),
                count => format!("{count} hosts in ~/.ssh/config "),
            };
            if display_width(label) + display_width(&count) < inner.width {
                put_right_text(b, inner, y, &count, dim);
            }
        }
        let row = Rect::new(inner.x, y + 1, inner.width, 1);
        let style = Style::default().fg(p.text).bg(p.surface0);
        b.set_style(row, style);
        let text = Rect::new(row.x + 1, row.y, row.width - 1, 1);
        let at = text_editor::render(b, text, editor, style);
        if editor.is_empty() {
            let placeholder = form.placeholder(field);
            let style = style.fg(p.overlay0);
            put_text(b, text.x, text.y, text.width, &placeholder, style);
        }
        if field == form.focus {
            cursor = at;
        }
        hits.fields
            .push((Rect::new(inner.x, y, inner.width, 2), field));
        y += 2;
        if field == Field::Address {
            let list = Rect::new(inner.x, y, inner.width, host_rows);
            if form.focus == field && host_rows > 0 {
                hits.hosts = hosts(b, list, form, p);
            }
            y += host_rows;
        }
    }
    let (text, color) = match note {
        Note::None => return (hits, cursor),
        Note::Wrong(text) => (text.as_str(), p.red),
        Note::Cancelled => ("cancelled, nothing is saved", p.overlay0),
    };
    let area = Rect::new(inner.x + 1, y + 1, inner.width - 2, note_rows);
    paragraph(b, area, text, base.fg(color));
    (hits, cursor)
}

fn hosts(b: &mut Buffer, list: Rect, form: &AddMachineOverlay, p: &Palette) -> Vec<(Rect, String)> {
    let hosts = form.suggestions();
    let visible = usize::from(list.height);
    let start = reveal_scroll(0, form.picked.unwrap_or(0), visible, hosts.len());
    let mut hits = Vec::new();
    for (row, host) in hosts.iter().skip(start).take(visible).enumerate() {
        let rect = Rect::new(list.x, list.y + row as u16, list.width, 1);
        let style = if form.picked == Some(start + row) {
            Style::default()
                .fg(p.accent_foreground())
                .bg(p.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.text).bg(p.panel_bg)
        };
        b.set_style(rect, style);
        let text = crate::ui::text::truncate_end(host, usize::from(rect.width.saturating_sub(4)));
        put_text(b, rect.x + 3, rect.y, rect.width - 3, text.as_ref(), style);
        hits.push((rect, host.to_string()));
    }
    render_scrollbar(b, list, start, hosts.len(), p);
    hits
}

/// The three things it does, how far it is, and what there is to say about that.
fn steps(b: &mut Buffer, inner: Rect, step: &Step, p: &Palette) {
    let base = Style::default().bg(p.panel_bg);
    let (machine, at, mark) = match step {
        Step::Fill(_) => return,
        Step::Working { machine, stage, .. } => (machine, *stage, ("◐", p.yellow)),
        Step::Person {
            machine, needed, ..
        } => {
            let at = match needed {
                PersonNeeded::Login | PersonNeeded::HostKey => Stage::Connect,
                PersonNeeded::Install | PersonNeeded::Update | PersonNeeded::Restart => {
                    Stage::Check
                }
            };
            (machine, at, ("!", p.yellow))
        }
        Step::Failed { machine, stage, .. } => (machine, *stage, ("×", p.red)),
    };
    let host = &machine.target;
    for (row, (stage, text)) in [
        (Stage::Connect, format!("connect to {host}")),
        (Stage::Check, "check herdr there".to_owned()),
        (Stage::Save, format!("save it as {}", machine.label)),
    ]
    .into_iter()
    .enumerate()
    {
        let (mark, color, text_color) = match stage.cmp(&at) {
            std::cmp::Ordering::Less => ("✓", p.green, p.text),
            std::cmp::Ordering::Equal => (mark.0, mark.1, p.text),
            std::cmp::Ordering::Greater => ("·", p.overlay0, p.overlay0),
        };
        let y = inner.y + 2 + row as u16;
        put_text(b, inner.x + 1, y, 1, mark, base.fg(color));
        let width = inner.width - 4;
        let text = crate::ui::text::truncate_end(&text, usize::from(width));
        put_text(b, inner.x + 3, y, width, text.as_ref(), base.fg(text_color));
    }
    let (text, color) = match step {
        Step::Working {
            stage: Stage::Saved,
            ..
        } => (
            "Saved. It shows in the sidebar in a moment.".to_owned(),
            p.green,
        ),
        Step::Person {
            opening: Some(_), ..
        } => ("opening a tab…".to_owned(), p.overlay0),
        Step::Person { needed, .. } => (person_text(*needed, host), p.text),
        Step::Failed { message, .. } => (format!("{message}\nNothing is saved."), p.red),
        Step::Fill(_) | Step::Working { .. } => return,
    };
    let top = 6;
    let area = Rect::new(
        inner.x + 1,
        inner.y + top,
        inner.width - 2,
        inner.height - top - 2,
    );
    paragraph(b, area, &text, base.fg(color));
}

fn person_text(needed: PersonNeeded, host: &str) -> String {
    match needed {
        PersonNeeded::Login => format!(
            "{host} did not take a key without asking. Type the password or the passphrase in a tab on this computer."
        ),
        PersonNeeded::HostKey => format!(
            "This computer does not know the host key of {host} yet. A tab shows it: compare it, then say yes or no there."
        ),
        PersonNeeded::Install => format!(
            "Herdr is not installed on {host}. A tab on this computer asks whether to install it there."
        ),
        PersonNeeded::Update => format!(
            "The Herdr on {host} does not fit this one. A tab on this computer asks whether to replace it."
        ),
        PersonNeeded::Restart => format!(
            "The Herdr server that runs on {host} does not fit this one. A tab on this computer asks whether to stop it, with the programs in its panes."
        ),
    }
}

/// Wraps `text`. It can come from another machine.
fn paragraph(b: &mut Buffer, area: Rect, text: &str, style: Style) {
    let text = text.lines().map(visible_line).collect::<Vec<_>>();
    Widget::render(
        Paragraph::new(text.join("\n"))
            .style(style)
            .wrap(Wrap { trim: false }),
        area,
        b,
    );
}
