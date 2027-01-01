//! Links that closed while the client's remotes were dormant (fork issue 337).
//!
//! A dormant client sends nothing to its remote machines (fork issue 260), and
//! a saved machine's far bridge exits after a minute with no bytes either way.
//! So a dormant link usually closes on its own. That is not a failure anyone
//! needs to see: the tab keeps its last picture, and the next input or focus
//! reconnects. Until the link is back, input meant for it is held here and
//! delivered in order once the endpoint takes input again. A reconnect that
//! really fails ends the episode and shows the usual error. Held input reaches only the
//! program it was typed at: when the far server restarted, or the pane's terminal was
//! replaced, meanwhile, it is dropped and the person is told.
//! (fork issue 337)

use std::collections::{BTreeMap, HashMap};

use super::ClientEndpointId;
use crate::protocol::ClientMessage;

/// The most input messages held for one quiet reconnect. Each message is one
/// batched read of keys or a paste, so this is far more than a person types
/// during a reconnect of a few seconds.
const MAX_HELD_INPUT: usize = 256;

/// What input for an endpoint reaches: its server's boot and the terminal behind each pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InputTarget {
    pub(crate) boot_id: String,
    /// Pane id to terminal id; `None` from an endpoint that does not report them.
    pub(crate) pane_terminals: Option<BTreeMap<String, String>>,
}

/// What becomes of the input held for a link that is back.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Rejoin {
    /// The same program takes it: deliver it, oldest first.
    Deliver(Vec<ClientMessage>),
    /// The far server restarted meanwhile: the held input was dropped.
    Restarted,
    /// What the input was typed at, or what it would reach, is not known: the held input
    /// was dropped, and nothing says the server restarted.
    Unknown,
    /// A pane the input was for has another terminal now: the held input was dropped.
    PaneReplaced,
}

/// Endpoints whose link closed quietly while dormant and is not back yet, with what
/// their screen showed when it closed, and the input held for one of them.
#[derive(Debug, Default)]
pub(crate) struct QuietLinks {
    lost: HashMap<ClientEndpointId, Option<InputTarget>>,
    held_for: Option<ClientEndpointId>,
    held: Vec<ClientMessage>,
    overflowed: bool,
    /// The latest activation asked for while its endpoint's link was quietly away.
    activation: Option<super::EndpointActivationIntent>,
}

impl QuietLinks {
    /// The link to `endpoint_id` closed while dormant: keep quiet about it. `typed_at` is
    /// what the screen, kept as it was, shows: input held for it goes there or nowhere.
    pub(crate) fn lose(&mut self, endpoint_id: &ClientEndpointId, typed_at: Option<InputTarget>) {
        // A second loss before it is back keeps the first: the screen did not change.
        self.lost.entry(endpoint_id.clone()).or_insert(typed_at);
    }

    pub(crate) fn is_lost(&self, endpoint_id: &ClientEndpointId) -> bool {
        self.lost.contains_key(endpoint_id)
    }

    pub(crate) fn any_lost(&self) -> bool {
        !self.lost.is_empty()
    }

    pub(crate) fn lost(&self) -> Vec<ClientEndpointId> {
        self.lost.keys().cloned().collect()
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

    /// The link to `endpoint_id` is back and takes input, reaching `now_at`: the episode
    /// ends. Its held input is delivered only when it reaches the program it was typed at:
    /// the same server boot and, for pane input, the same terminal behind the pane.
    pub(crate) fn rejoined(
        &mut self,
        endpoint_id: &ClientEndpointId,
        now_at: Option<&InputTarget>,
    ) -> Rejoin {
        let Some(typed_at) = self.lost.remove(endpoint_id) else {
            return Rejoin::Deliver(Vec::new());
        };
        if self.held_for.as_ref() != Some(endpoint_id) {
            return Rejoin::Deliver(Vec::new());
        }
        self.held_for = None;
        self.overflowed = false;
        let held = std::mem::take(&mut self.held);
        if held.is_empty() {
            return Rejoin::Deliver(held);
        }
        let (Some(typed_at), Some(now_at)) = (typed_at, now_at) else {
            // What it was typed at, or what it would reach, is unknown: never guess.
            return Rejoin::Unknown;
        };
        if typed_at.boot_id != now_at.boot_id {
            return Rejoin::Restarted;
        }
        if let Some(before) = &typed_at.pane_terminals {
            let now = now_at.pane_terminals.as_ref();
            let replaced = held.iter().any(|message| match message {
                ClientMessage::ClientShellPaneInput { pane_id, .. } => {
                    before.get(pane_id) != now.and_then(|now| now.get(pane_id))
                }
                _ => false,
            });
            if replaced {
                return Rejoin::PaneReplaced;
            }
        }
        Rejoin::Deliver(held)
    }

    /// Holds `intent`, an activation asked for while its endpoint's link is quietly away,
    /// in place of any held before; `None` clears it, as a request that could start does.
    pub(crate) fn hold_activation(&mut self, intent: Option<super::EndpointActivationIntent>) {
        self.activation = intent;
    }

    pub(crate) fn holds_activation(&self) -> bool {
        self.activation.is_some()
    }

    /// The target of the activation held for `endpoint_id`, taken once its link is back.
    pub(crate) fn take_activation_target(
        &mut self,
        endpoint_id: &ClientEndpointId,
    ) -> Option<crate::client::shell::ClientEndpointFocusTarget> {
        if self
            .activation
            .as_ref()
            .is_some_and(|intent| &intent.endpoint_id == endpoint_id)
        {
            return self.activation.take().and_then(|intent| intent.target);
        }
        None
    }

    /// A reconnect after dormancy failed visibly: an activation held for it is dropped.
    pub(crate) fn drop_activation(&mut self, endpoint_id: &ClientEndpointId) {
        if self
            .activation
            .as_ref()
            .is_some_and(|intent| &intent.endpoint_id == endpoint_id)
        {
            self.activation = None;
        }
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
        self.lost.remove(endpoint_id).is_some()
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

    fn target() -> InputTarget {
        InputTarget {
            boot_id: "boot".into(),
            pane_terminals: None,
        }
    }

    fn delivered(rejoin: Rejoin) -> Vec<ClientMessage> {
        match rejoin {
            Rejoin::Deliver(held) => held,
            other => panic!("not delivered: {other:?}"),
        }
    }

    #[test]
    fn input_for_a_quietly_lost_link_is_held_in_order_until_it_rejoins() {
        let mut links = QuietLinks::default();
        assert!(
            !links.hold(&remote(), key("x")),
            "a live link holds nothing"
        );
        links.lose(&remote(), Some(target()));
        assert!(links.hold(&remote(), key("l")));
        assert!(links.hold(&remote(), key("s")));
        assert!(!links.hold(&ClientEndpointId::Local, key("q")));
        assert_eq!(
            delivered(links.rejoined(&remote(), Some(&target()))),
            vec![key("l"), key("s")]
        );
        assert!(!links.is_lost(&remote()));
        assert!(delivered(links.rejoined(&remote(), Some(&target()))).is_empty());
    }

    #[test]
    fn a_failed_quiet_reconnect_drops_its_held_input() {
        let mut links = QuietLinks::default();
        links.lose(&remote(), Some(target()));
        links.hold(&remote(), key("l"));
        assert!(links.give_up(&remote()));
        assert!(!links.give_up(&remote()));
        links.lose(&remote(), Some(target()));
        assert!(delivered(links.rejoined(&remote(), Some(&target()))).is_empty());
    }

    #[test]
    fn held_input_never_delivers_a_tail_without_its_head() {
        let mut links = QuietLinks::default();
        links.lose(&remote(), Some(target()));
        for index in 0..MAX_HELD_INPUT + 3 {
            assert!(links.hold(&remote(), key(&index.to_string())));
        }
        let held = delivered(links.rejoined(&remote(), Some(&target())));
        assert_eq!(held.len(), MAX_HELD_INPUT);
        assert_eq!(held.first(), Some(&key("0")));
    }

    #[test]
    fn held_input_reaches_only_the_program_it_was_typed_at() {
        let pane_key = |pane: &str| ClientMessage::ClientShellPaneInput {
            pane_id: pane.into(),
            events: Vec::new(),
        };
        let with_terminals = |boot: &str, terminals: &[(&str, &str)]| InputTarget {
            boot_id: boot.into(),
            pane_terminals: Some(
                terminals
                    .iter()
                    .map(|(pane, terminal)| ((*pane).into(), (*terminal).into()))
                    .collect(),
            ),
        };
        let typed_at = with_terminals("boot", &[("w1:p1", "term_a"), ("w1:p2", "term_b")]);
        let rejoin = |now_at: Option<InputTarget>| {
            let mut links = QuietLinks::default();
            links.lose(&remote(), Some(typed_at.clone()));
            links.hold(&remote(), pane_key("w1:p1"));
            links.rejoined(&remote(), now_at.as_ref())
        };
        assert_eq!(
            rejoin(Some(typed_at.clone())),
            Rejoin::Deliver(vec![pane_key("w1:p1")])
        );
        // Another pane's terminal changing does not matter.
        assert!(matches!(
            rejoin(Some(with_terminals("boot", &[("w1:p1", "term_a")]))),
            Rejoin::Deliver(_)
        ));
        assert_eq!(
            rejoin(Some(with_terminals("boot-2", &[("w1:p1", "term_a")]))),
            Rejoin::Restarted
        );
        assert_eq!(
            rejoin(Some(with_terminals("boot", &[("w1:p1", "term_c")]))),
            Rejoin::PaneReplaced
        );
        assert_eq!(
            rejoin(Some(with_terminals("boot", &[]))),
            Rejoin::PaneReplaced
        );
        assert_eq!(rejoin(None), Rejoin::Unknown);
    }
}
