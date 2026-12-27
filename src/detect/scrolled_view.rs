//! How a scrolled-up fullscreen app looks, for agents whose detection
//! manifest is upstream's and so has no `[answer_anchor]` (fork issue 606).
//! These apps draw a button near the bottom while their view is scrolled up.

use super::Agent;
use crate::api::schema::PaneApplicationScrollIntent;

struct ScrolledButton {
    agent: Agent,
    /// Words of the button; any one of them is enough.
    words: &'static [&'static str],
    bottom: PaneApplicationScrollIntent,
}

/// Measured on Codex 0.180.0 and pi 1.12.0.
const BUTTONS: &[ScrolledButton] = &[
    ScrolledButton {
        agent: Agent::Codex,
        words: &["↓ Back to bottom · esc"],
        bottom: PaneApplicationScrollIntent::CtrlEnd,
    },
    ScrolledButton {
        agent: Agent::Pi,
        words: &["↓ Jump to latest message"],
        bottom: PaneApplicationScrollIntent::CtrlEnd,
    },
];

/// The button sits above the prompt box, and pi draws its busy line between
/// them. Higher rows are transcript.
const BUTTON_ROWS: usize = 14;

/// The key that takes `agent`'s app to its bottom, when `screen` shows it
/// scrolled up.
pub(crate) fn bottom_key(agent: Agent, screen: &str) -> Option<PaneApplicationScrollIntent> {
    BUTTONS
        .iter()
        .find(|button| button.agent == agent && button.shows(screen))
        .map(|button| button.bottom)
}

impl ScrolledButton {
    fn shows(&self, screen: &str) -> bool {
        screen
            .trim_end()
            .lines()
            .rev()
            .take(BUTTON_ROWS)
            .any(|row| self.words.iter().any(|words| row.contains(words)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_counts_near_the_bottom_only() {
        let button = ScrolledButton {
            agent: Agent::Codex,
            words: &["go down ↓"],
            bottom: PaneApplicationScrollIntent::CtrlEnd,
        };
        let screen =
            |below: usize| format!("text\nmore go down ↓ text\n{}\n\n", "row\n".repeat(below));
        assert!(button.shows(&screen(1)));
        assert!(button.shows(&screen(BUTTON_ROWS - 1)));
        assert!(!button.shows(&screen(BUTTON_ROWS)));
        assert!(!button.shows("text\nrow"));
        assert!(!button.shows(""));
    }
}
