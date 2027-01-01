//! Opt-in repeat window after a prefix pane move (`ui.repeat_time_ms`), like
//! tmux `repeat-time`. Client-only presentation state: the server never sees it.

use super::render::display_width;
use super::*;

fn repeatable(action: crate::input::KeybindAction) -> bool {
    use crate::input::KeybindAction::{
        FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, SwapPaneDown, SwapPaneLeft,
        SwapPaneRight, SwapPaneUp,
    };
    matches!(
        action,
        FocusPaneLeft
            | FocusPaneDown
            | FocusPaneUp
            | FocusPaneRight
            | SwapPaneLeft
            | SwapPaneDown
            | SwapPaneUp
            | SwapPaneRight
    )
}

impl ClientShellState {
    pub(super) fn repeat_window_open(&self) -> bool {
        self.repeat_until.is_some()
    }

    /// A prefix binding just ran: open the window when it is a pane move.
    pub(super) fn open_repeat_window(
        &mut self,
        binding: &crate::input::KeybindMatch,
        return_mode: ClientShellMode,
    ) {
        if self.config.repeat_time.is_zero() || return_mode != ClientShellMode::Terminal {
            return;
        }
        if matches!(binding, crate::input::KeybindMatch::Action(action) if repeatable(*action)) {
            self.repeat_until = Some(std::time::Instant::now() + self.config.repeat_time);
        }
    }

    /// A key that waits for a switch is for the window that is open now: it stays open for
    /// as long as the key can wait. Else the key would reach the pane as text.
    pub(super) fn keep_repeat_window(&mut self, wait: std::time::Duration) {
        let now = std::time::Instant::now();
        if let Some(deadline) = self.repeat_until.as_mut().filter(|at| now < **at) {
            *deadline = (*deadline).max(now + wait + self.config.repeat_time);
        }
    }

    /// Whether `key` moves the pane again in the open window.
    pub(super) fn is_repeat_move(&self, key: &crate::input::TerminalKey) -> bool {
        let open = self
            .repeat_until
            .is_some_and(|deadline| std::time::Instant::now() < deadline);
        open && !self.config.repeat_time.is_zero()
            && matches!(
                crate::input::resolve_prefix_binding(&self.config.keybinds.keybinds, key),
                Some(crate::input::KeybindMatch::Action(action)) if repeatable(action)
            )
    }

    /// In terminal mode with the window open: a pane-move key moves again and
    /// restarts the window (true, key consumed). Any other key ends the window
    /// and is left for normal routing (false).
    pub(super) fn take_repeat_move(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(deadline) = self.repeat_until.take() else {
            return false;
        };
        outcome.repaint = true;
        if std::time::Instant::now() >= deadline || self.config.repeat_time.is_zero() {
            return false;
        }
        match crate::input::resolve_prefix_binding(&self.config.keybinds.keybinds, key) {
            Some(binding @ crate::input::KeybindMatch::Action(action)) if repeatable(action) => {
                self.repeat_until = Some(std::time::Instant::now() + self.config.repeat_time);
                self.record_binding(binding, outcome);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn tick_repeat_window(&mut self, now: std::time::Instant) -> bool {
        if self.repeat_until.is_some_and(|deadline| now >= deadline) {
            self.repeat_until = None;
            return true;
        }
        false
    }
}

/// A chip at the bottom-right of the pane area while the window is open, so it
/// is clear the move keys are being taken. Clear of the SYNC chip at the left.
pub(super) fn paint(
    buffer: &mut Buffer,
    area: Rect,
    syncing: bool,
    palette: &Palette,
) -> Option<Rect> {
    if area.is_empty() {
        return None;
    }
    let text = " REPEAT ";
    let width = display_width(text);
    let min_width = width + if syncing { 24 } else { 0 };
    if area.width < min_width {
        return None;
    }
    let rect = Rect::new(area.right() - width, area.bottom() - 1, width, 1);
    buffer.set_stringn(
        rect.x,
        rect.y,
        text,
        usize::from(rect.width),
        Style::default()
            .fg(palette.fill_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD),
    );
    Some(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_sits_bottom_right_and_yields_to_a_narrow_sync_row() {
        let palette = ClientShellConfig::from_config(&Config::default()).palette;
        let area = Rect::new(0, 0, 40, 3);
        let mut buffer = Buffer::empty(area);
        let rect = paint(&mut buffer, area, false, &palette).unwrap();
        let text: String = (rect.x..rect.right())
            .map(|x| buffer[(x, rect.y)].symbol())
            .collect();
        assert_eq!((text.as_str(), rect.right(), rect.y), (" REPEAT ", 40, 2));
        assert!(paint(&mut buffer, Rect::new(0, 0, 20, 3), true, &palette).is_none());
    }
}
