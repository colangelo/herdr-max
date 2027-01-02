//! The note over the open pane while its machine is away (`ui.ghosts`, fork issue 630).
//!
//! The last picture stays, dimmed, and a small box in it says why. It is no overlay:
//! the lists, the prefix keys and the mouse work on, and an overlay covers it. Only
//! what would go to the pane goes nowhere, and Enter tries the machine now.
//!
//! It comes after ten quiet seconds, or with the first thing that is typed and dropped
//! (fork issue 667). The note stays until a new picture is there, so that the old one is
//! never taken for a live one. One that has just come stays a moment longer, but the
//! pane takes what is typed again.

use std::time::{Duration, Instant};

use super::palette::put_key_bar;
use super::render::{display_width, panel, put_right_text, put_text};
use super::*;
use crate::raw_input::RawInputEvent;
use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};

const WIDTH: u16 = 40;
const HEIGHT: u16 = 8;
/// A note that is there for less would flash.
const SHOWN_FOR_AT_LEAST: Duration = Duration::from_secs(1);

/// When the client tries a lost machine again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NextTry {
    /// An attempt is running.
    Now,
    At(Instant),
    /// With the next input: nobody has used the window for a while.
    OnInput,
}

#[derive(Clone)]
pub(super) struct PaneNote {
    endpoint_id: ClientEndpointId,
    since: Instant,
    /// Before that it does not go.
    stays_until: Instant,
    /// At the last tick it was not that late yet.
    is_new: bool,
    /// The new picture is there.
    over: bool,
    text: NoteText,
}

/// What the note says. The tick writes it, a draw only reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct NoteText {
    title: String,
    away: String,
    /// What a person has to do on that machine.
    needs: Option<&'static str>,
    next: String,
    /// Whether Enter can bring the next attempt forward.
    can_try: bool,
}

impl ClientShellState {
    /// The note over the picture on screen, if there is one.
    fn shown_pane_note(&self) -> Option<&PaneNote> {
        self.pane_note
            .as_ref()
            .filter(|note| note.endpoint_id == self.active_endpoint_id)
            .filter(|_| !self.mobile_layout_active())
    }

    /// Whether the open pane is an old picture. What a person types then goes nowhere.
    pub(crate) fn pane_note_shown(&self) -> bool {
        self.shown_pane_note().is_some_and(|note| !note.over)
    }

    /// Whether the note is on screen, over an old picture or the new one.
    pub(super) fn pane_note_drawn(&self) -> bool {
        self.shown_pane_note().is_some()
    }

    /// The new picture is there.
    pub(super) fn end_pane_note(&mut self) {
        let note = self.pane_note.take().filter(|note| note.is_new);
        self.pane_note = note.map(|note| PaneNote {
            over: true,
            text: NoteText {
                title: format!("{} is back", self.endpoint_label(&note.endpoint_id)),
                next: "you can type again".to_owned(),
                ..NoteText::default()
            },
            ..note
        });
    }

    /// Something a person typed or pasted at `endpoint_id` was dropped, or went out to a
    /// machine that was gone. The next tick says so, if nothing on screen does yet.
    pub(crate) fn typed_into_a_loss(&mut self, endpoint_id: &ClientEndpointId) {
        let mut endpoints = self.endpoints.iter();
        let endpoint = endpoints.find(|endpoint| &endpoint.endpoint_id == endpoint_id);
        let since = endpoint.and_then(|endpoint| endpoint.lost_since());
        self.typed_into_loss = since.map(|since| (endpoint_id.clone(), since));
    }

    /// Whether the open pane belongs to a machine that was lost a moment ago, which
    /// nothing on screen says yet.
    pub(crate) fn loss_is_held(&self, endpoint_id: &ClientEndpointId) -> bool {
        !self.mobile_layout_active()
            && self.endpoints.iter().any(|endpoint| {
                &endpoint.endpoint_id == endpoint_id
                    && endpoint.presence() == super::ghosts::Presence::Held
            })
    }

    /// Brings the note to `now`. Returns true when it says something else than before.
    pub(crate) fn tick_pane_note(
        &mut self,
        now: Instant,
        next_try: impl Fn(&ClientEndpointId) -> Option<NextTry>,
    ) -> bool {
        let note = self.next_pane_note(now, next_try);
        let text = |note: &Option<PaneNote>| note.as_ref().map(|note| note.text.clone());
        let changed = text(&note) != text(&self.pane_note);
        self.pane_note = note;
        changed
    }

    fn next_pane_note(
        &self,
        now: Instant,
        next_try: impl Fn(&ClientEndpointId) -> Option<NextTry>,
    ) -> Option<PaneNote> {
        if !self.multi_endpoint_active() || self.pane_surface.is_none() {
            return None;
        }
        let id = &self.active_endpoint_id;
        let mut endpoints = self.endpoints.iter();
        let endpoint = endpoints.find(|endpoint| &endpoint.endpoint_id == id)?;
        let shown = self.pane_note.as_ref();
        let shown = shown.filter(|note| &note.endpoint_id == id);
        let online = endpoint.status == ClientEndpointStatus::Online;
        if let Some(note) = shown.filter(|note| note.over && online) {
            return (now < note.stays_until).then(|| note.clone());
        }
        let shown = shown.filter(|note| !note.over);
        let typed = self.typed_into_loss.as_ref();
        let typed = typed
            .filter(|(lost, _)| lost == id)
            .map(|(_, since)| *since);
        let since = match endpoint.presence() {
            super::ghosts::Presence::Away { .. } => {
                shown.map(|note| note.since).or(endpoint.lost_since())
            }
            super::ghosts::Presence::Held if typed.is_some() && typed == endpoint.lost_since() => {
                shown.map(|note| note.since).or(typed)
            }
            // Until the new picture is there.
            _ if self.config.ghosts.on() && endpoint.status != ClientEndpointStatus::Disabled => {
                shown.map(|note| note.since)
            }
            _ => None,
        }?;
        let next = next_try(id).filter(|_| !online);
        let away = now.saturating_duration_since(since).as_secs();
        let stays_until = shown.map_or(now + SHOWN_FOR_AT_LEAST, |note| note.stays_until);
        Some(PaneNote {
            endpoint_id: id.clone(),
            since,
            stays_until,
            is_new: now < stays_until,
            over: false,
            text: NoteText {
                title: if online {
                    format!("{} is back", endpoint.label)
                } else {
                    format!("{} is away", endpoint.label)
                },
                away: match away {
                    // The label of these is "now".
                    0..=9 => format!("for {}s", away.max(1)),
                    _ => format!("for {}", crate::ui::text::relative_time_label(away, 0)),
                },
                needs: if online {
                    None
                } else if self.machine_diagnostics.required_for(endpoint) {
                    Some("it asks for a login")
                } else if endpoint.status == ClientEndpointStatus::Attention {
                    Some("it answers with an error")
                } else {
                    None
                },
                next: match next {
                    Some(NextTry::At(at)) if at > now => {
                        let left = at - now + std::time::Duration::from_millis(999);
                        format!("next try in {}s", left.as_secs())
                    }
                    Some(NextTry::At(_) | NextTry::Now) => "trying now".to_owned(),
                    Some(NextTry::OnInput) => "next try with your next key".to_owned(),
                    None => "waiting for its screen".to_owned(),
                },
                can_try: matches!(next, Some(NextTry::At(_) | NextTry::OnInput)),
            },
        })
    }

    /// Enter in the note, and a click on it.
    fn try_open_machine_now(&mut self, outcome: &mut ClientShellInput) {
        self.retry_open_machine();
        outcome.repaint = true;
    }

    /// Takes a key that would go to the pane under the note.
    pub(super) fn pane_note_takes_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !self.pane_note_shown() {
            return false;
        }
        if key.code == KeyCode::Enter && key.modifiers == KeyModifiers::NONE {
            self.try_open_machine_now(outcome);
        }
        true
    }

    pub(super) fn handle_pane_note_event(
        &mut self,
        event: &RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let RawInputEvent::Mouse(mouse) = event else {
            return false;
        };
        if self.overlay.is_some() || !contains(self.hits.pane_note, (mouse.column, mouse.row)) {
            return false;
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => self.try_open_machine_now(outcome),
            MouseEventKind::Up(MouseButton::Left) => {}
            _ => return false,
        }
        true
    }

    /// Dims the old picture, and the tabs, which are of the same machine.
    pub(super) fn dim_old_picture(&self, frame: &mut FrameData, areas: &[Rect]) {
        if !self.pane_note_shown() {
            return;
        }
        for area in areas {
            let area = area.intersection(Rect::new(0, 0, frame.width, frame.height));
            for y in area.y..area.bottom() {
                let start = usize::from(y) * usize::from(frame.width);
                let row = start + usize::from(area.x)..start + usize::from(area.right());
                for cell in &mut frame.cells[row] {
                    cell.modifier |= Modifier::DIM.bits();
                }
            }
        }
        // There is nothing to type into.
        frame.cursor = None;
    }

    /// Draws the box in the middle of `area`. `None` without a note, or without room.
    pub(super) fn paint_pane_note(&self, buffer: &mut Buffer, area: Rect) -> Option<Rect> {
        let note = self.shown_pane_note()?;
        let text = &note.text;
        let palette = &self.config.palette;
        let area = area.intersection(buffer.area);
        let (width, height) = (WIDTH.min(area.width), HEIGHT.min(area.height));
        if width < 16 || height < 4 {
            return None;
        }
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let inner = panel(buffer, rect, palette.accent, palette.panel_bg)?;
        let line = Rect::new(inner.x + 1, inner.y, inner.width - 2, 1);
        let style = |color| Style::default().fg(color).bg(palette.panel_bg);
        put_right_text(buffer, line, line.y, &text.away, style(palette.overlay0));
        let title = line.width.saturating_sub(display_width(&text.away) + 1);
        put_text(
            buffer,
            line.x,
            line.y,
            title,
            &text.title,
            style(palette.text).add_modifier(Modifier::BOLD),
        );
        let body = [
            text.needs.map(|needs| (needs, style(palette.yellow))),
            Some((text.next.as_str(), style(palette.text))),
            (!note.over).then_some(("what you type goes nowhere", style(palette.overlay0))),
        ];
        let bottom = inner.bottom().saturating_sub(1);
        for (y, (text, style)) in
            (line.y + 1 + u16::from(height == HEIGHT)..bottom).zip(body.into_iter().flatten())
        {
            put_text(buffer, line.x, y, line.width, text, style);
        }
        if text.can_try {
            let row = Rect::new(inner.x, bottom, inner.width, 1);
            put_key_bar(buffer, row, &[("enter", "try now")], palette);
        }
        Some(rect)
    }
}
