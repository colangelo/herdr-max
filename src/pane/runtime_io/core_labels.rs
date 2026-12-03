//! The facts and writes of `herdr.seen` and `herdr.pinned` label sharing between herdr and
//! herdr-core (openspec/changes/core-phase4, D11): what the label thread
//! reads from core's events and what the server's reducer asks it to write.
//! Pure data.

/// A terminal's address in this server's primary core session (`t7`).
pub(crate) type CoreAddress = String;

/// The size core gave one of herdr's terminals (a `size` event, or the
/// listing at subscribe): another viewer sized it when it is not herdr's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CoreSize {
    pub(crate) address: CoreAddress,
    pub(crate) rows: u16,
    pub(crate) cols: u16,
}

/// Typing a person did through a viewer of one of herdr's terminals (a Rex
/// block running `hc attach`), as core reports it on a core with
/// `max.viewer_input`: herdr never sees those keys itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CoreViewerInput {
    pub(crate) address: CoreAddress,
    /// Core's best guess that typed text is still unsent.
    pub(crate) draft: bool,
    /// Unix ms of the last typing through a viewer.
    pub(crate) at_ms: u64,
    /// How many characters the draft holds, when core says (a core that
    /// does not leaves it `None`, and every draft counts as long).
    pub(crate) draft_len: Option<u32>,
}

/// Whether a send typed from the API may go now, given what core says a
/// person typed through another viewer (rex-viewer D7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewerDraft {
    /// No draft (or core reports none): type as usual.
    Clear,
    /// A fresh draft: hold the send back.
    Fresh,
    /// A draft nobody has touched for its window, or that held a send for
    /// the longest wait: go ahead, clearing the line first.
    Stale { chars: Option<u32>, at_ms: u64 },
}

/// What the viewer subscription tells the server about a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CoreViewerFact {
    Size(CoreSize),
    Input(CoreViewerInput),
}

/// What core says about one of herdr's terminals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Observed {
    pub(crate) turn: u64,
    /// `herdr.seen`; a missing or unreadable label is `None`, never `0`.
    pub(crate) seen: Option<u64>,
    /// `herdr.pinned` present and non-empty.
    pub(crate) pinned: bool,
}

/// One fact from core's event stream, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CoreFact {
    /// Every matching terminal, at subscribe or after `missed`.
    Snapshot(Vec<(CoreAddress, Observed)>),
    /// A terminal that newly matches (`created`, or `labels` with a record).
    Upsert {
        address: CoreAddress,
        observed: Observed,
    },
    Turn {
        address: CoreAddress,
        turn: u64,
    },
    Labels {
        address: CoreAddress,
        seen: Option<u64>,
        pinned: bool,
    },
    Gone {
        address: CoreAddress,
    },
    /// The subscription ended; a snapshot starts it again.
    Disconnected,
}

/// A label herdr writes on one terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LabelWrite {
    Seen {
        address: CoreAddress,
        turn: u64,
    },
    /// `herdr.pinned=1`, or `herdr.pinned=` (removes it).
    Pinned {
        address: CoreAddress,
        pinned: bool,
    },
}
