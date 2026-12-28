//! How much input of each kind the terminal sent, for the client log (fork issue 660). When a
//! window stops taking clicks or keys, this tells whether they still arrive. Only numbers: no
//! key, no text and no place of the pointer.

use std::time::{Duration, Instant};

use crate::raw_input::RawInputEvent;
use crossterm::event::{KeyEventKind, MouseButton, MouseEventKind};

/// The shortest time between two lines in the log.
const EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) keys: u32,
    pub(super) texts: u32,
    pub(super) left: u32,
    pub(super) right: u32,
    pub(super) middle: u32,
    pub(super) scrolls: u32,
    pub(super) moves: u32,
    pub(super) focus: u32,
}

impl Counts {
    fn add(&mut self, event: &RawInputEvent) {
        let count = match event {
            RawInputEvent::Key(key) if key.kind != KeyEventKind::Release => &mut self.keys,
            RawInputEvent::Text(_) | RawInputEvent::Paste(_) => &mut self.texts,
            RawInputEvent::OuterFocusGained | RawInputEvent::OuterFocusLost => &mut self.focus,
            RawInputEvent::Mouse(mouse) => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => &mut self.left,
                MouseEventKind::Down(MouseButton::Right) => &mut self.right,
                MouseEventKind::Down(MouseButton::Middle) => &mut self.middle,
                MouseEventKind::Moved | MouseEventKind::Drag(_) => &mut self.moves,
                MouseEventKind::Up(_) => return,
                MouseEventKind::ScrollUp
                | MouseEventKind::ScrollDown
                | MouseEventKind::ScrollLeft
                | MouseEventKind::ScrollRight => &mut self.scrolls,
            },
            _ => return,
        };
        *count = count.saturating_add(1);
    }
}

#[derive(Debug)]
pub(super) struct InputCounts {
    since: Instant,
    counts: Counts,
}

impl InputCounts {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            since: now,
            counts: Counts::default(),
        }
    }

    /// Counts `events`. Returns what came since the last time, once a minute at most.
    pub(super) fn count(&mut self, events: &[RawInputEvent], now: Instant) -> Option<Counts> {
        events.iter().for_each(|event| self.counts.add(event));
        let due = now.saturating_duration_since(self.since) >= EVERY;
        if !due || self.counts == Counts::default() {
            return None;
        }
        self.since = now;
        Some(std::mem::take(&mut self.counts))
    }

    pub(super) fn log(&mut self, events: &[RawInputEvent], now: Instant) {
        if let Some(counts) = self.count(events, now) {
            tracing::info!(
                keys = counts.keys,
                texts = counts.texts,
                left = counts.left,
                right = counts.right,
                middle = counts.middle,
                scrolls = counts.scrolls,
                moves = counts.moves,
                focus = counts.focus,
                "input that arrived"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_counts_each_kind_and_tells_once_a_minute() {
        let start = Instant::now();
        let mut counts = InputCounts::new(start);
        // Moves, a left click, a right press, a wheel step and a key.
        let input = b"\x1b[<35;4;4M\x1b[<0;4;4M\x1b[<0;4;4m\x1b[<2;4;4M\x1b[<64;4;4Ma\x1b[<35;5;4M";
        let events = crate::raw_input::parse_framed_input(input);
        assert_eq!(counts.count(&events, start), None, "too soon");
        let expected = Counts {
            left: 1,
            right: 1,
            scrolls: 1,
            moves: 2,
            ..Counts::default()
        };
        let told = counts.count(&[], start + EVERY).expect("counts");
        assert_eq!(told.keys + told.texts, 1);
        assert_eq!(
            Counts {
                keys: 0,
                texts: 0,
                ..told
            },
            expected
        );
        assert_eq!(counts.count(&[], start + EVERY * 3), None, "nothing came");
    }
}
