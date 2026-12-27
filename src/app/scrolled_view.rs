//! Whether a pane's view is scrolled up, and the way back to its bottom
//! (fork issues 606 and 619).

use bytes::Bytes;

use crate::api::schema::PaneApplicationScrollIntent;
use crate::terminal::{TerminalRuntime, TerminalState};

/// Who has the pane's view scrolled up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScrolledView {
    /// herdr's own scrollback.
    Herdr,
    /// The application, with the key that takes it to its bottom.
    Application(PaneApplicationScrollIntent),
}

impl ScrolledView {
    /// Reads the pane's screen, unless herdr itself has the view scrolled up.
    pub(crate) fn of(terminal: &TerminalState, runtime: &TerminalRuntime) -> Option<Self> {
        if runtime
            .scroll_metrics()
            .is_some_and(|metrics| metrics.offset_from_bottom > 0)
        {
            return Some(Self::Herdr);
        }
        if !runtime.alternate_screen_active() {
            return None;
        }
        let agent = terminal.effective_known_agent()?;
        let screen = runtime.detection_text();
        crate::detect::manifest::answer_anchor(agent)
            .filter(|anchor| anchor.shows_scrolled_up(&screen))
            .map(|anchor| anchor.bottom_intent())
            .or_else(|| crate::detect::scrolled_view::bottom_key(agent, &screen))
            .map(Self::Application)
    }

    /// For a person or command that asks for the bottom: the key of an agent
    /// whose screen does not show that it is scrolled up. At the bottom the key
    /// does nothing. A question on the screen gets no input (fork issue 626).
    pub(crate) fn assume_scrolled_up(
        terminal: &TerminalState,
        runtime: &TerminalRuntime,
    ) -> Option<Self> {
        (terminal.state != crate::detect::AgentState::Blocked
            && runtime.alternate_screen_active()
            && terminal
                .effective_known_agent()
                .is_some_and(crate::detect::scrolled_view::scrolls_with_ctrl))
        .then_some(Self::Application(PaneApplicationScrollIntent::CtrlEnd))
    }

    pub(crate) fn scroll_to_bottom(self, runtime: &TerminalRuntime) -> Result<(), String> {
        match self {
            Self::Herdr => runtime.scroll_reset(),
            Self::Application(intent) => {
                let bytes = runtime
                    .encode_application_scroll(intent, 1)
                    .filter(|bytes| !bytes.is_empty())
                    .ok_or_else(|| "the application takes no scroll input".to_string())?;
                runtime
                    .try_send_bytes(Bytes::from(bytes))
                    .map_err(|err| err.to_string())?;
            }
        }
        Ok(())
    }
}
