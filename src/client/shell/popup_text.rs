//! Text of the popup terminal (fork issue 712): marking, copying and scrolling
//! it as in a pane. The server describes the popup in a row of its own among the
//! panes; without that row every key and click goes to the popup's program.

use crossterm::event::{KeyCode, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};

use super::*;
use crate::input::{KeybindAction, KeybindMatch, TerminalKey};
use crate::protocol::PaneSurfacePane;

/// What the prefix, or a direct key, does over a popup.
fn is_text_action(action: KeybindAction) -> bool {
    matches!(
        action,
        KeybindAction::CopyMode | KeybindAction::ScrollToBottom
    ) || copy_mode::copy_scroll_action(action).is_some()
}

/// The popup's row, taken out of the panes so that nothing takes it for one.
pub(super) fn take_popup_pane(surface: &mut PaneSurfaceFrame) -> Option<PaneSurfacePane> {
    let popup = surface.popup.as_deref()?;
    let index = surface
        .panes
        .iter()
        .position(|pane| pane.pane_id == popup.terminal_id)?;
    Some(surface.panes.remove(index))
}

impl ClientShellState {
    pub(super) fn is_popup(&self, id: &str) -> bool {
        self.popup_terminal_id.as_deref() == Some(id)
    }

    /// What copy mode and the scroll keys work on: the popup, else the focused pane.
    pub(super) fn text_pane_id(&self) -> Option<String> {
        (self.popup_terminal_id.clone()).or_else(|| self.focused_pane_id())
    }

    pub(super) fn text_hit(&self, id: &str) -> Option<&PaneHit> {
        let mut hits = self.hits.panes.iter().chain(&self.hits.popup);
        hits.find(|hit| hit.pane_id == id)
    }

    pub(super) fn text_pane(&self, id: &str) -> Option<&PaneSurfacePane> {
        let surface = self.pane_surface.as_ref()?;
        let mut panes = surface.panes.iter().chain(&self.popup_pane);
        panes.find(|pane| pane.pane_id == id)
    }

    /// Whether the window reads the keys itself, for copy mode or after the prefix.
    pub(super) fn popup_keys_are_ours(&self) -> bool {
        self.popup_pane.is_some()
            && matches!(self.mode, ClientShellMode::Copy | ClientShellMode::Prefix)
    }

    /// A key over the popup. False when it is the program's.
    pub(super) fn popup_text_key(
        &mut self,
        key: &TerminalKey,
        target: &ClientInputTarget,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(own_screen) = (self.popup_pane.as_ref()).map(|pane| pane.alternate_screen_active)
        else {
            return false;
        };
        if matches!(key.code, KeyCode::Modifier(_)) {
            return self.popup_keys_are_ours();
        }
        match self.mode {
            ClientShellMode::Copy => {
                self.copy_mode_key(key, outcome);
                true
            }
            ClientShellMode::Prefix => self.popup_key_after_prefix(key, target, outcome),
            _ => {
                if self.key_ends_selection(key, outcome) {
                    return true;
                }
                // Such a program may use the prefix itself, and at once.
                if own_screen {
                    return false;
                }
                let keybinds = &self.config.keybinds;
                if let Some(binding) = text_binding(crate::input::resolve_direct_binding(
                    &keybinds.keybinds,
                    key,
                )) {
                    self.record_binding(binding, outcome);
                    return true;
                }
                if !keybinds.matches_prefix(key) {
                    return false;
                }
                self.popup_prefix = Some(key.clone());
                self.mode = ClientShellMode::Prefix;
                outcome.repaint = true;
                true
            }
        }
    }

    fn popup_key_after_prefix(
        &mut self,
        key: &TerminalKey,
        target: &ClientInputTarget,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let prefix = self.popup_prefix.take();
        self.mode = self.copy_or_terminal_mode();
        outcome.repaint = true;
        let keybinds = &self.config.keybinds;
        let twice = keybinds.matches_prefix(key);
        if !twice {
            if key.code == KeyCode::Esc {
                return true;
            }
            if let Some(binding) = text_binding(crate::input::resolve_prefix_binding(
                &keybinds.keybinds,
                key,
            )) {
                self.record_binding(binding, outcome);
                return true;
            }
        }
        if self.mode == ClientShellMode::Copy {
            return true;
        }
        if let Some(prefix) = prefix.filter(|_| !twice) {
            let release = prefix.clone().with_kind(KeyEventKind::Release);
            self.push_pane_key(target.clone(), prefix, outcome);
            self.push_pane_key(target.clone(), release, outcome);
        }
        false
    }

    /// The mouse over the popup. False when it is the program's.
    pub(super) fn popup_text_mouse(
        &mut self,
        hit: &PaneHit,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.popup_pane.is_none() {
            return false;
        }
        if self.selection_mouse(mouse, outcome) {
            return true;
        }
        if mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return false;
        }
        let previous = self.drop_selection(outcome);
        if hit.mouse_reporting || !super::contains(hit.inner_rect, (mouse.column, mouse.row)) {
            return false;
        }
        self.begin_selection(hit, mouse, previous, outcome);
        true
    }
}

fn text_binding(binding: Option<KeybindMatch>) -> Option<KeybindMatch> {
    binding.filter(
        |binding| matches!(binding, KeybindMatch::Action(action) if is_text_action(*action)),
    )
}
