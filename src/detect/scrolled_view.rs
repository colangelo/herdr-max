//! How a scrolled-up fullscreen app looks, where the `[answer_anchor]` of a
//! detection manifest does not say it (fork issue 606).
//! These apps draw a button near the bottom while their view is scrolled up.

use super::Agent;
use crate::api::schema::PaneApplicationScrollIntent;

struct ScrolledButton {
    agent: Agent,
    /// Words of the button; any one of them is enough.
    words: &'static [&'static str],
}

/// Measured on Claude Code 2.1.358, Codex 0.180.0 and pi 1.12.0.
const BUTTONS: &[ScrolledButton] = &[
    // Its manifest knows the button over the prompt box. A question that waits
    // below the view takes the box away and has its own words.
    ScrolledButton {
        agent: Agent::Claude,
        words: &["Waiting for your answer ·"],
    },
    ScrolledButton {
        agent: Agent::Codex,
        words: &["↓ Back to bottom · esc"],
    },
    ScrolledButton {
        agent: Agent::Pi,
        words: &["↓ Jump to latest message"],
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
        .any(|button| button.agent == agent && button.shows(screen))
        .then_some(PaneApplicationScrollIntent::CtrlEnd)
}

/// Whether `agent`'s fullscreen view goes to its top and bottom on Ctrl+Home
/// and Ctrl+End. Its plain Home and End move the cursor in the prompt.
pub(crate) fn scrolls_with_ctrl(agent: Agent) -> bool {
    BUTTONS.iter().any(|button| button.agent == agent)
}

/// Every agent with a button, and one wording of it.
#[cfg(test)]
pub(crate) fn buttons_for_test() -> impl Iterator<Item = (Agent, &'static str)> {
    BUTTONS.iter().map(|button| (button.agent, button.words[0]))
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
