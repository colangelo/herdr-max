//! Holds back an Esc that would stop a working agent by accident, because the
//! person pressed it while reading further up (fork issue 606).
//!
//! Only the decision is here: which typed Esc is sent, with the time passed
//! in. What "working" and "scrolled up" mean, the note and the jump to the
//! bottom are the caller's (`server::headless::scrolled_esc`).

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

use crate::protocol::{ClientKeyCode, ClientKeyKind, ClientPaneInputEvent, SemanticNotification};

/// Esc again this soon after the held one is the same impatient gesture.
const SETTLE: Duration = Duration::from_secs(1);
/// From the first held press until its note ends; a later Esc is a first one.
const WINDOW: Duration = SemanticNotification::PANE_NOTE_DURATION;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EscVerdict {
    /// Send it.
    Forward,
    /// The first held press: send nothing, show the note.
    Hold,
    /// Send nothing.
    Swallow,
}

#[derive(Debug, Clone, Copy)]
struct Held {
    first_at: Instant,
    /// The latest press was not sent, so its repeats and release are not.
    down: bool,
}

/// One client's held Esc presses, by pane.
#[derive(Debug)]
pub(crate) struct ScrolledEscGuard<P> {
    held: HashMap<P, Held>,
}

impl<P> Default for ScrolledEscGuard<P> {
    fn default() -> Self {
        Self {
            held: HashMap::new(),
        }
    }
}

impl<P: Copy + Eq + Hash> ScrolledEscGuard<P> {
    /// A press while the pane's agent works. `scrolled_up` reads the screen,
    /// so it is asked only when no window is open.
    pub(crate) fn press(
        &mut self,
        pane: P,
        now: Instant,
        scrolled_up: impl FnOnce() -> bool,
    ) -> EscVerdict {
        self.held
            .retain(|_, held| now.saturating_duration_since(held.first_at) < WINDOW);
        if let Some(held) = self.held.get_mut(&pane) {
            held.down = now.saturating_duration_since(held.first_at) < SETTLE;
            return if held.down {
                EscVerdict::Swallow
            } else {
                EscVerdict::Forward
            };
        }
        if !scrolled_up() {
            return EscVerdict::Forward;
        }
        self.held.insert(
            pane,
            Held {
                first_at: now,
                down: true,
            },
        );
        EscVerdict::Hold
    }

    /// A press that is sent whatever the window says.
    pub(crate) fn press_sent(&mut self, pane: P) {
        if let Some(held) = self.held.get_mut(&pane) {
            held.down = false;
        }
    }

    /// A repeat or release follows its press, however long the key is down,
    /// and never counts as a second press.
    pub(crate) fn follow(&mut self, pane: P, kind: ClientKeyKind) -> EscVerdict {
        let Some(held) = self.held.get_mut(&pane).filter(|held| held.down) else {
            return EscVerdict::Forward;
        };
        if kind == ClientKeyKind::Release {
            held.down = false;
        }
        EscVerdict::Swallow
    }
}

/// The kind of a lone Esc key event. Pasted or committed text, Alt chords and
/// Esc with any modifier are something else.
pub(crate) fn lone_esc(event: &ClientPaneInputEvent) -> Option<ClientKeyKind> {
    match event {
        ClientPaneInputEvent::Key {
            code: ClientKeyCode::Esc,
            modifiers: 0,
            kind,
            ..
        } => Some(*kind),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANE: u32 = 1;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn first_press_is_held_and_asks_for_the_note_once() {
        let start = Instant::now();
        let mut guard = ScrolledEscGuard::default();
        assert_eq!(guard.press(PANE, start, || false), EscVerdict::Forward);
        assert_eq!(guard.press(PANE, start, || true), EscVerdict::Hold);
        assert_eq!(
            guard.press(PANE, at(start, 10), || panic!("no second screen read")),
            EscVerdict::Swallow
        );
        assert_eq!(
            guard.press(2, at(start, 10), || true),
            EscVerdict::Hold,
            "another pane has its own window"
        );
    }

    #[test]
    fn presses_inside_the_first_second_are_swallowed_and_never_extend_it() {
        let start = Instant::now();
        let mut guard = ScrolledEscGuard::default();
        guard.press(PANE, start, || true);
        for ms in [100, 400, 700, 999] {
            assert_eq!(
                guard.press(PANE, at(start, ms), || true),
                EscVerdict::Swallow,
                "{ms} ms"
            );
        }
        assert_eq!(
            guard.press(PANE, at(start, 1000), || true),
            EscVerdict::Forward
        );
    }

    #[test]
    fn a_later_press_goes_through_until_the_note_ends() {
        let start = Instant::now();
        let mut guard = ScrolledEscGuard::default();
        guard.press(PANE, start, || true);
        assert_eq!(
            guard.press(PANE, at(start, 3999), || true),
            EscVerdict::Forward,
            "the view may still be scrolled up"
        );
        assert_eq!(
            guard.press(PANE, at(start, 4000), || true),
            EscVerdict::Hold
        );
    }

    #[test]
    fn a_held_press_swallows_its_repeat_and_release() {
        let start = Instant::now();
        let mut guard = ScrolledEscGuard::default();
        assert_eq!(
            guard.follow(PANE, ClientKeyKind::Release),
            EscVerdict::Forward,
            "a release of a press that was sent"
        );
        guard.press(PANE, start, || true);
        for _ in 0..50 {
            assert_eq!(
                guard.follow(PANE, ClientKeyKind::Repeat),
                EscVerdict::Swallow
            );
        }
        assert_eq!(
            guard.follow(PANE, ClientKeyKind::Release),
            EscVerdict::Swallow
        );
        assert_eq!(
            guard.press(PANE, at(start, 1500), || true),
            EscVerdict::Forward
        );
        assert_eq!(
            guard.follow(PANE, ClientKeyKind::Release),
            EscVerdict::Forward
        );
    }

    #[test]
    fn a_press_sent_to_a_dialog_keeps_its_release_and_the_window() {
        let start = Instant::now();
        let mut guard = ScrolledEscGuard::default();
        guard.press(PANE, start, || true);
        guard.press_sent(PANE);
        assert_eq!(
            guard.follow(PANE, ClientKeyKind::Release),
            EscVerdict::Forward
        );
        assert_eq!(
            guard.press(PANE, at(start, 500), || true),
            EscVerdict::Swallow
        );
    }

    #[test]
    fn only_an_esc_key_without_modifiers_is_a_lone_esc() {
        let esc = |modifiers| ClientPaneInputEvent::Key {
            code: ClientKeyCode::Esc,
            modifiers,
            kind: ClientKeyKind::Press,
            repeat_count: 1,
            shifted_codepoint: None,
            generated_text: None,
            tracks_release: true,
            physical_key_id: None,
            windows_record: None,
        };
        assert_eq!(lone_esc(&esc(0)), Some(ClientKeyKind::Press));
        assert_eq!(
            lone_esc(&esc(crossterm::event::KeyModifiers::ALT.bits())),
            None
        );
        for text in ["\x1b", "\x1b[A"] {
            assert_eq!(
                lone_esc(&ClientPaneInputEvent::TextCommit(text.into())),
                None
            );
            assert_eq!(lone_esc(&ClientPaneInputEvent::Paste(text.into())), None);
        }
    }
}
