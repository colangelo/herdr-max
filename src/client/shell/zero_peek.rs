//! A look at the space numbered 0 that goes back by itself (fork issue 588):
//! while the status entries of the top bar are held down, or with
//! `keys.peek_workspace_zero`. A double click on the entries goes there for
//! good, and another one goes back.

use std::time::{Duration, Instant};

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

use super::*;
use crate::input::{KeybindAction, KeybindMatch};

/// Shorter is a click, so the first half of a double click shows nothing.
const HOLD: Duration = Duration::from_millis(200);
pub(super) const DOUBLE_CLICK: Duration = Duration::from_millis(350);

pub(super) type Space = (ClientEndpointId, String);
/// The space that shows, and the one that showed before it.
#[derive(Default)]
pub(super) struct ShownSpaces {
    now: Option<Space>,
    before: Option<Space>,
}

type HeldKey = crate::input::InputLeaseKey<u8>;

/// A way to the zero space that ends by itself.
pub(super) enum ZeroPeek {
    /// The button is down, not long enough yet: the space shows at `deadline`.
    Waiting { deadline: Instant },
    /// The zero space shows, and `from` comes back at the end.
    Showing {
        from: Space,
        zero: Space,
        lasts: PeekWhile,
    },
}

#[derive(Clone, Copy)]
pub(super) enum PeekWhile {
    ButtonDown,
    /// The key that asked for it is down, on a terminal that reports releases.
    /// It is not known until the press is through.
    KeyDown {
        since: Instant,
        key: Option<HeldKey>,
    },
    /// Like the pane labels: for `ui.display_panes_ms`, or until the next key.
    Until(Instant),
}

impl ClientShellState {
    /// When the peek does its next step by itself.
    pub(super) fn zero_peek_deadline(&self) -> Option<Instant> {
        match self.zero_peek.as_ref()? {
            ZeroPeek::Waiting { deadline } => Some(*deadline),
            ZeroPeek::Showing { lasts, .. } => match lasts {
                PeekWhile::Until(deadline) => Some(*deadline),
                // Asked for without a key, from a list with the mouse.
                PeekWhile::KeyDown { since, key: None } => {
                    Some(*since + self.config.display_panes_duration)
                }
                PeekWhile::ButtonDown | PeekWhile::KeyDown { .. } => None,
            },
        }
    }

    pub(crate) fn tick_zero_peek(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        if self
            .zero_peek_deadline()
            .is_none_or(|deadline| now < deadline)
        {
            return;
        }
        match self.zero_peek.take() {
            Some(ZeroPeek::Waiting { .. }) => {
                self.last_status_click = None;
                self.show_zero_space(PeekWhile::ButtonDown, outcome);
            }
            Some(ZeroPeek::Showing { from, zero, .. }) => self.end_zero_peek(from, zero, outcome),
            None => {}
        }
    }

    fn show_zero_space(&mut self, lasts: PeekWhile, outcome: &mut ClientShellInput) {
        let zero = match lasts {
            PeekWhile::ButtonDown => self.status_zero_space(),
            PeekWhile::KeyDown { .. } | PeekWhile::Until(_) => self.zero_space(),
        };
        let (Some(from), Some(zero)) = (self.shown_space(), zero) else {
            return;
        };
        if from != zero && self.focus_space(&zero, outcome) {
            self.zero_peek = Some(ZeroPeek::Showing { from, zero, lasts });
        }
    }

    // ---- the button

    pub(super) fn press_status_entries(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        let double = self
            .last_status_click
            .take()
            .is_some_and(|last| now.duration_since(last) <= DOUBLE_CLICK);
        let Some(zero) = self.status_zero_space() else {
            return;
        };
        if double {
            if self.shown_space().as_ref() != Some(&zero) {
                self.focus_space(&zero, outcome);
            } else if let Some(before) = self.shown_spaces.before.clone() {
                if !self.space_is_gone(&before) {
                    self.focus_space(&before, outcome);
                }
            }
        } else {
            self.last_status_click = Some(now);
            self.zero_peek = Some(ZeroPeek::Waiting {
                deadline: now + HOLD,
            });
        }
    }

    /// The mouse during a peek; whether the event was the peek's own. A peek
    /// of the button also ends with an event that shows its release got lost.
    /// A click during a peek of the key goes where it goes, so that one stays.
    pub(super) fn zero_peek_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(peek) = self.zero_peek.take() else {
            return false;
        };
        let of_key = matches!(
            peek,
            ZeroPeek::Showing {
                lasts: PeekWhile::KeyDown { .. } | PeekWhile::Until(_),
                ..
            }
        );
        match mouse.kind {
            MouseEventKind::Down(_) if of_key => return false,
            MouseEventKind::ScrollUp
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight => {}
            _ if of_key => {}
            MouseEventKind::Drag(MouseButton::Left) => {
                self.zero_peek = Some(peek);
                return true;
            }
            _ => {
                if let ZeroPeek::Showing { from, zero, .. } = peek {
                    self.end_zero_peek(from, zero, outcome);
                }
                return mouse.kind == MouseEventKind::Up(MouseButton::Left);
            }
        }
        self.zero_peek = Some(peek);
        false
    }

    // ---- the key

    pub(super) fn press_zero_peek_key(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        if self.zero_peek.is_some() {
            return;
        }
        let lasts = if self.host_reports_key_releases {
            PeekWhile::KeyDown {
                since: now,
                key: None,
            }
        } else {
            PeekWhile::Until(now + self.config.display_panes_duration)
        };
        self.show_zero_space(lasts, outcome);
    }

    /// A key pressed during a peek of the key ends it and goes no further, as
    /// with the pane labels. The peek's own key, which a terminal without
    /// releases sends again and again while it is held, makes it last.
    pub(super) fn zero_peek_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if matches!(key.code, KeyCode::Modifier(_)) {
            return false;
        }
        let until = Instant::now() + self.config.display_panes_duration;
        let own = matches!(
            crate::input::resolve_direct_binding(&self.config.keybinds.keybinds, key),
            Some(KeybindMatch::Action(KeybindAction::PeekWorkspaceZero))
        );
        match self.zero_peek.as_mut() {
            Some(ZeroPeek::Showing {
                lasts: PeekWhile::Until(deadline),
                ..
            }) if own => *deadline = until,
            Some(ZeroPeek::Showing {
                lasts: PeekWhile::KeyDown { .. } | PeekWhile::Until(_),
                ..
            }) => {
                if let Some(ZeroPeek::Showing { from, zero, .. }) = self.zero_peek.take() {
                    self.end_zero_peek(from, zero, outcome);
                }
            }
            _ => return false,
        }
        true
    }

    /// The press of `key` is through: a peek it started is its own.
    pub(super) fn name_zero_peek_key(&mut self, pressed: HeldKey) {
        if let Some(ZeroPeek::Showing {
            lasts: PeekWhile::KeyDown { key, .. },
            ..
        }) = self.zero_peek.as_mut()
        {
            key.get_or_insert(pressed);
        }
    }

    /// Held, the key's release ends the peek. Tapped, the peek stays a while.
    pub(super) fn release_zero_peek_key(
        &mut self,
        released: HeldKey,
        now: Instant,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ZeroPeek::Showing { lasts, .. }) = self.zero_peek.as_mut() else {
            return;
        };
        let PeekWhile::KeyDown { since, key } = *lasts else {
            return;
        };
        if key != Some(released) {
            return;
        }
        if now.duration_since(since) < HOLD {
            *lasts = PeekWhile::Until(since + self.config.display_panes_duration);
        } else if let Some(ZeroPeek::Showing { from, zero, .. }) = self.zero_peek.take() {
            self.end_zero_peek(from, zero, outcome);
        }
    }

    // ---- the spaces

    /// Back to `from`, unless the person went to a third space meanwhile or
    /// `from` is gone. The zero space may not be reported as shown yet.
    fn end_zero_peek(&mut self, from: Space, zero: Space, outcome: &mut ClientShellInput) {
        let went_on = self
            .shown_space()
            .is_some_and(|shown| shown != from && shown != zero);
        if !went_on && !self.space_is_gone(&from) && self.focus_space(&from, outcome) {
            self.zero_peek_left = Some(zero);
        }
    }

    fn space_is_gone(&self, space: &Space) -> bool {
        space.0 == self.active_endpoint_id
            && self.snapshot.as_deref().is_some_and(|snapshot| {
                !snapshot
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.workspace_id == space.1)
            })
    }

    /// After every new snapshot of the active machine.
    pub(super) fn note_shown_space(&mut self) {
        let Some(shown) = self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_workspace_id.as_ref())
        else {
            return;
        };
        let same = self
            .shown_spaces
            .now
            .as_ref()
            .is_some_and(|now| now.0 == self.active_endpoint_id && now.1 == *shown);
        if !same {
            let now = (self.active_endpoint_id.clone(), shown.clone());
            self.shown_spaces.before = self.shown_spaces.now.replace(now);
        }
    }

    fn focus_space(&mut self, space: &Space, outcome: &mut ClientShellInput) -> bool {
        outcome.repaint = true;
        self.focus_or_activate(
            space.0.clone(),
            ClientEndpointFocusTarget::Workspace(space.1.clone()),
            outcome,
        )
    }

    pub(super) fn shown_space(&self) -> Option<Space> {
        let shown = self.snapshot.as_deref()?.focused_workspace_id.clone()?;
        Some((self.active_endpoint_id.clone(), shown))
    }

    /// The space the status entries lead to. They are of the machine of the open pane,
    /// so that is its own number 0, and the one of the list when it has none.
    pub(super) fn status_zero_space(&self) -> Option<Space> {
        let own = self.snapshot.as_deref().and_then(|snapshot| {
            let entries = super::list_order::machine_spaces(snapshot, &self.config, None);
            let mut entries = entries.into_iter();
            let zero = entries.find(|entry| entry.visible_index == WorkspaceEntry::ZERO)?;
            let workspace = snapshot.workspaces.get(zero.index)?;
            Some((
                self.active_endpoint_id.clone(),
                workspace.workspace_id.clone(),
            ))
        });
        own.or_else(|| self.zero_space())
    }

    /// The space `prefix+0` goes to.
    pub(super) fn zero_space(&self) -> Option<Space> {
        if let Some(rows) = self.lists().merged_spaces() {
            let mut rows = rows.into_iter();
            let zero = rows.find(|row| row.entry.visible_index == WorkspaceEntry::ZERO)?;
            let endpoint = &self.endpoints[zero.machine.index];
            return Some((
                endpoint.endpoint_id.clone(),
                zero.workspace().workspace_id.clone(),
            ));
        }
        let snapshot = self.snapshot.as_deref()?;
        let entry = self
            .navigation_workspace_entries(snapshot)
            .into_iter()
            .find(|entry| entry.visible_index == WorkspaceEntry::ZERO)?;
        let workspace = snapshot.workspaces.get(entry.index)?;
        Some((
            self.active_endpoint_id.clone(),
            workspace.workspace_id.clone(),
        ))
    }
}
