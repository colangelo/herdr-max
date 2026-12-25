//! The `ui.agent_panel_order` and `ui.workspace_order` lines: which agents (and
//! so which spaces) a priority sort puts first, as a comma string such as
//! `"blocked, working, background, done, idle"` (fork issue 419).
//!
//! One parser and one ranking serve both lists. An agent takes the slot of the
//! first token it matches; when the line names `background`, an agent held
//! Working by its own background work matches that and not `working` (fork issue
//! 535). Tokens left out follow the listed ones in the order the priority sorts
//! always had (blocked, done, working, idle); a left-out `background` matches
//! nothing. With no line set the order is exactly that built-in one.

use crate::api::schema::AgentStatus;

use super::model::UiConfig;

/// One slot of an order line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderToken {
    Blocked,
    Working,
    /// An agent with background activity that is not working in a foreground turn.
    Background,
    /// Finished and not seen yet.
    Done,
    /// Seen, or no agent state.
    Idle,
}

impl OrderToken {
    const NAMES: &'static str = "blocked, working, background, done, idle";

    fn parse(word: &str) -> Option<Self> {
        match word {
            "blocked" => Some(Self::Blocked),
            "working" => Some(Self::Working),
            "background" => Some(Self::Background),
            "done" => Some(Self::Done),
            "idle" => Some(Self::Idle),
            _ => None,
        }
    }
}

/// The order the priority sorts had before the lines existed.
const BUILT_IN: [OrderToken; 4] = [
    OrderToken::Blocked,
    OrderToken::Done,
    OrderToken::Working,
    OrderToken::Idle,
];

/// What `rank` gives an agent no token matches. It sorts after every slot.
const UNMATCHED: u8 = 5;

/// A parsed order line. The default is the built-in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusOrder {
    tokens: [OrderToken; 5],
    len: usize,
    /// A line was set: an agent with no state then counts as idle.
    explicit: bool,
}

impl Default for StatusOrder {
    fn default() -> Self {
        let mut tokens = [OrderToken::Idle; 5];
        tokens[..BUILT_IN.len()].copy_from_slice(&BUILT_IN);
        Self {
            tokens,
            len: BUILT_IN.len(),
            explicit: false,
        }
    }
}

impl StatusOrder {
    /// Parses the line behind `ui.<key>`. Unknown and repeated tokens are
    /// skipped and each is named in the returned warnings; a line with no
    /// usable token is the built-in order.
    pub fn parse(key: &str, line: &str) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut listed: Vec<OrderToken> = Vec::new();
        for word in line.split(',') {
            let word = word.trim().to_ascii_lowercase();
            if word.is_empty() {
                continue;
            }
            match OrderToken::parse(&word) {
                None => warnings.push(format!(
                    "ui.{key}: unknown token {word:?}; skipping it (use {})",
                    OrderToken::NAMES
                )),
                Some(token) if listed.contains(&token) => {
                    warnings.push(format!("ui.{key}: duplicate token {word:?}; skipping it"));
                }
                Some(token) => listed.push(token),
            }
        }
        if listed.is_empty() {
            return (Self::default(), warnings);
        }
        for token in BUILT_IN {
            if !listed.contains(&token) {
                listed.push(token);
            }
        }
        let mut tokens = [OrderToken::Idle; 5];
        tokens[..listed.len()].copy_from_slice(&listed);
        (
            Self {
                tokens,
                len: listed.len(),
                explicit: true,
            },
            warnings,
        )
    }

    /// Whether a line was set, as against the built-in order.
    pub fn is_set(&self) -> bool {
        self.explicit
    }

    /// Whether `rank` reads the background flag, so a caller can skip the lookup.
    pub fn wants_background(&self) -> bool {
        self.tokens[..self.len].contains(&OrderToken::Background)
    }

    /// The slot of an agent: the index of the first token it matches, lower
    /// first. An agent no token matches ranks after every slot. `background`
    /// says the agent belongs in the `background` slot; a Working one then
    /// leaves the `working` slot, provided the line names `background`.
    pub fn rank(&self, status: AgentStatus, background: bool) -> u8 {
        let background = background && self.wants_background();
        self.tokens[..self.len]
            .iter()
            .position(|token| match token {
                OrderToken::Blocked => status == AgentStatus::Blocked,
                OrderToken::Working => status == AgentStatus::Working && !background,
                OrderToken::Background => background,
                OrderToken::Done => status == AgentStatus::Done,
                OrderToken::Idle => {
                    status == AgentStatus::Idle || (self.explicit && status == AgentStatus::Unknown)
                }
            })
            .map_or(UNMATCHED, |index| index as u8)
    }
}

impl UiConfig {
    /// The order of the agent panel under `agent_panel_sort = "priority"`.
    pub fn agent_panel_status_order(&self) -> StatusOrder {
        self.status_order("agent_panel_order", self.agent_panel_order.as_deref())
    }

    /// The order of the spaces list under `workspace_sort = "priority"`.
    pub fn workspace_status_order(&self) -> StatusOrder {
        self.status_order("workspace_order", self.workspace_order.as_deref())
    }

    fn status_order(&self, key: &str, line: Option<&str>) -> StatusOrder {
        line.map_or_else(StatusOrder::default, |line| StatusOrder::parse(key, line).0)
    }

    /// Warnings for both order lines.
    pub fn status_order_diagnostics(&self) -> Vec<String> {
        [
            ("agent_panel_order", self.agent_panel_order.as_deref()),
            ("workspace_order", self.workspace_order.as_deref()),
        ]
        .into_iter()
        .filter_map(|(key, line)| Some(StatusOrder::parse(key, line?).1))
        .flatten()
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [AgentStatus; 5] = [
        AgentStatus::Blocked,
        AgentStatus::Done,
        AgentStatus::Working,
        AgentStatus::Idle,
        AgentStatus::Unknown,
    ];

    fn parsed(line: &str) -> (Vec<OrderToken>, Vec<String>) {
        let (order, warnings) = StatusOrder::parse("agent_panel_order", line);
        (order.tokens[..order.len].to_vec(), warnings)
    }

    #[test]
    fn parse_keeps_listed_order_ignoring_spaces_and_case() {
        let (tokens, warnings) = parsed(" Blocked,working ,  BACKGROUND , done,idle");
        assert_eq!(
            tokens,
            [
                OrderToken::Blocked,
                OrderToken::Working,
                OrderToken::Background,
                OrderToken::Done,
                OrderToken::Idle
            ]
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn parse_puts_left_out_tokens_after_the_listed_in_the_built_in_order() {
        let (tokens, warnings) = parsed("working, background");
        assert_eq!(
            tokens,
            [
                OrderToken::Working,
                OrderToken::Background,
                OrderToken::Blocked,
                OrderToken::Done,
                OrderToken::Idle
            ]
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn parse_skips_unknown_and_duplicate_tokens_with_a_warning_each() {
        let (tokens, warnings) = parsed("idle, bogus, idle, blocked");
        assert_eq!(
            tokens,
            [
                OrderToken::Idle,
                OrderToken::Blocked,
                OrderToken::Done,
                OrderToken::Working
            ]
        );
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("ui.agent_panel_order") && warnings[0].contains("bogus"));
        assert!(warnings[1].contains("duplicate"));
    }

    #[test]
    fn parse_of_an_empty_or_all_invalid_line_is_the_built_in_order() {
        assert_eq!(parsed("").0.len(), 4);
        assert_eq!(StatusOrder::parse("k", " , ").0, StatusOrder::default());
        let (order, warnings) = StatusOrder::parse("k", "nope");
        assert_eq!(order, StatusOrder::default());
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn built_in_order_ranks_as_the_priority_sorts_always_did() {
        let order = StatusOrder::default();
        let ranks = ALL.map(|status| order.rank(status, true));
        assert!(ranks.windows(2).all(|pair| pair[0] < pair[1]), "{ranks:?}");
        assert!(!order.wants_background());
    }

    #[test]
    fn background_ranks_by_its_place_in_the_line() {
        let (first, _) = StatusOrder::parse("k", "background, working, done, blocked, idle");
        assert!(first.rank(AgentStatus::Idle, true) < first.rank(AgentStatus::Working, false));
        let (after, _) = StatusOrder::parse("k", "working, background, done, blocked, idle");
        assert!(after.rank(AgentStatus::Working, false) < after.rank(AgentStatus::Idle, true));
        assert!(after.rank(AgentStatus::Idle, true) < after.rank(AgentStatus::Done, false));
        // A left-out background token matches nothing.
        let (left_out, _) = StatusOrder::parse("k", "working, idle");
        assert!(!left_out.wants_background());
        assert_eq!(
            left_out.rank(AgentStatus::Idle, true),
            left_out.rank(AgentStatus::Idle, false)
        );
    }

    #[test]
    fn a_set_line_counts_an_agent_with_no_state_as_idle() {
        let (order, _) = StatusOrder::parse("k", "idle, blocked");
        assert_eq!(
            order.rank(AgentStatus::Unknown, false),
            order.rank(AgentStatus::Idle, false)
        );
    }
}
