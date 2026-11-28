//! Links that closed while the client's remotes were dormant (fork issue 337).
//!
//! A dormant client sends nothing to its remote machines (fork issue 260), and
//! a saved machine's far bridge exits after a minute with no bytes either way.
//! So a dormant link usually closes on its own. That is not a failure anyone
//! needs to see: the tab keeps its last picture, and the next input or focus
//! reconnects. Until the link is back, input meant for it is held here and
//! delivered in order once the endpoint takes input again. A reconnect that
//! really fails ends the episode and shows the usual error.
//! (https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/337)

use std::collections::HashSet;

use super::ClientEndpointId;
use crate::protocol::ClientMessage;

/// The most input messages held for one quiet reconnect. Each message is one
/// batched read of keys or a paste, so this is far more than a person types
/// during a reconnect of a few seconds.
const MAX_HELD_INPUT: usize = 256;

/// Endpoints whose link closed quietly while dormant and is not back yet, and
/// the input held for one of them.
#[derive(Debug, Default)]
pub(crate) struct QuietLinks {
    lost: HashSet<ClientEndpointId>,
    held_for: Option<ClientEndpointId>,
    held: Vec<ClientMessage>,
    overflowed: bool,
}

impl QuietLinks {
    /// The link to `endpoint_id` closed while dormant: keep quiet about it.
    pub(crate) fn lose(&mut self, endpoint_id: &ClientEndpointId) {
        self.lost.insert(endpoint_id.clone());
    }

    pub(crate) fn is_lost(&self, endpoint_id: &ClientEndpointId) -> bool {
        self.lost.contains(endpoint_id)
    }

    pub(crate) fn any_lost(&self) -> bool {
        !self.lost.is_empty()
    }

    pub(crate) fn lost(&self) -> Vec<ClientEndpointId> {
        self.lost.iter().cloned().collect()
    }

    /// Holds `message` for `endpoint_id` while its link is quietly away.
    /// Returns false, holding nothing, when that link is not quietly away.
    /// Input held for another endpoint is dropped: it was typed for a
    /// machine that is no longer the one on screen.
    pub(crate) fn hold(&mut self, endpoint_id: &ClientEndpointId, message: ClientMessage) -> bool {
        if !self.is_lost(endpoint_id) {
            return false;
        }
        if self.held_for.as_ref() != Some(endpoint_id) {
            self.held.clear();
            self.overflowed = false;
            self.held_for = Some(endpoint_id.clone());
        }
        if self.held.len() < MAX_HELD_INPUT && !self.overflowed {
            self.held.push(message);
        } else {
            // Never deliver a tail without its head: once full, later input
            // is dropped, as it would be without a quiet reconnect.
            self.overflowed = true;
        }
        true
    }

    /// The link to `endpoint_id` is back and takes input: the episode ends
    /// and its held input is returned, oldest first.
    pub(crate) fn rejoined(&mut self, endpoint_id: &ClientEndpointId) -> Vec<ClientMessage> {
        if !self.lost.remove(endpoint_id) || self.held_for.as_ref() != Some(endpoint_id) {
            return Vec::new();
        }
        self.held_for = None;
        self.overflowed = false;
        std::mem::take(&mut self.held)
    }

    /// The quiet reconnect to `endpoint_id` failed, or the endpoint came back
    /// without taking input: the episode ends and its held input is dropped.
    /// Returns whether the link was quietly away.
    pub(crate) fn give_up(&mut self, endpoint_id: &ClientEndpointId) -> bool {
        if self.held_for.as_ref() == Some(endpoint_id) {
            self.held_for = None;
            self.held.clear();
            self.overflowed = false;
        }
        self.lost.remove(endpoint_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote() -> ClientEndpointId {
        ClientEndpointId::Ssh(
            super::super::ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        )
    }

    fn key(data: &str) -> ClientMessage {
        ClientMessage::Input {
            data: data.as_bytes().to_vec(),
        }
    }

    #[test]
    fn input_for_a_quietly_lost_link_is_held_in_order_until_it_rejoins() {
        let mut links = QuietLinks::default();
        assert!(
            !links.hold(&remote(), key("x")),
            "a live link holds nothing"
        );
        links.lose(&remote());
        assert!(links.hold(&remote(), key("l")));
        assert!(links.hold(&remote(), key("s")));
        assert!(!links.hold(&ClientEndpointId::Local, key("q")));
        assert_eq!(links.rejoined(&remote()), vec![key("l"), key("s")]);
        assert!(!links.is_lost(&remote()));
        assert!(links.rejoined(&remote()).is_empty());
    }

    #[test]
    fn a_failed_quiet_reconnect_drops_its_held_input() {
        let mut links = QuietLinks::default();
        links.lose(&remote());
        links.hold(&remote(), key("l"));
        assert!(links.give_up(&remote()));
        assert!(!links.give_up(&remote()));
        links.lose(&remote());
        assert!(links.rejoined(&remote()).is_empty());
    }

    #[test]
    fn held_input_never_delivers_a_tail_without_its_head() {
        let mut links = QuietLinks::default();
        links.lose(&remote());
        for index in 0..MAX_HELD_INPUT + 3 {
            assert!(links.hold(&remote(), key(&index.to_string())));
        }
        let held = links.rejoined(&remote());
        assert_eq!(held.len(), MAX_HELD_INPUT);
        assert_eq!(held.first(), Some(&key("0")));
    }
}
