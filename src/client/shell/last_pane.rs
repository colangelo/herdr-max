//! The pane shown before the current one, on any machine, for `keys.last_pane`
//! (fork issue 611). A server knows only the focus changes within itself, so
//! the client remembers which panes it showed.

use super::*;

/// A pane of one run of one machine's server. After a restart the same id can
/// be another pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ShownPane {
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) boot_id: String,
    pub(super) pane_id: String,
}

#[derive(Default)]
pub(super) struct ShownPanes {
    pub(super) now: Option<ShownPane>,
    before: Option<ShownPane>,
}

impl ClientShellState {
    /// After every new snapshot of the active machine. A peek at the zero space
    /// goes back by itself, so what it shows does not count.
    pub(super) fn note_shown_pane(&mut self) {
        if matches!(
            self.zero_peek,
            Some(super::zero_peek::ZeroPeek::Showing { .. })
        ) {
            return;
        }
        // Its answers can come after the way back was asked for.
        if self.zero_peek_left.is_some() && self.zero_peek_left == self.shown_space() {
            return;
        }
        self.zero_peek_left = None;
        let Some(shown) = self.snapshot.as_deref().and_then(|snapshot| {
            Some(ShownPane {
                endpoint_id: self.active_endpoint_id.clone(),
                boot_id: snapshot.boot_id.clone(),
                pane_id: snapshot.focused_pane_id.clone()?,
            })
        }) else {
            return;
        };
        if self.shown_panes.now.as_ref() != Some(&shown) {
            self.shown_panes.before = self.shown_panes.now.replace(shown);
            self.note_superspace_pane();
        }
    }

    /// The pane `keys.last_pane` goes to, while it still exists on a machine
    /// that is online.
    pub(super) fn last_pane(&self) -> Option<(ClientEndpointId, String)> {
        let before = self.shown_panes.before.as_ref()?;
        let endpoint = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == before.endpoint_id)?;
        let snapshot = if before.endpoint_id == self.active_endpoint_id {
            self.snapshot.as_deref()?
        } else {
            endpoint
                .snapshot
                .as_deref()
                .filter(|_| endpoint.status == ClientEndpointStatus::Online)?
        };
        (snapshot.boot_id == before.boot_id
            && snapshot
                .panes
                .iter()
                .any(|pane| pane.pane_id == before.pane_id))
        .then(|| (before.endpoint_id.clone(), before.pane_id.clone()))
    }
}
