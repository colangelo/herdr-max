//! The state words of a search, as in `@blocked core` (openspec sidebar-search
//! D7, fork issue 568), for the sidebar search and Go to.

use super::state_presentation::Background;
use crate::api::schema::AgentStatus;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Blocked,
    Working,
    Done,
    Idle,
    /// Its turn is over and work it launched still runs.
    Background,
}

/// A start of a name is enough, the first one that fits: `@b` is `blocked`.
const NAMES: [(&str, State); 8] = [
    ("blocked", State::Blocked),
    ("working", State::Working),
    ("done", State::Done),
    ("idle", State::Idle),
    ("background", State::Background),
    ("bg", State::Background),
    ("unread", State::Done),
    ("running", State::Working),
];

/// What the field shows after a lone `@`.
const CHOICES: &str = "b w d i bg";

impl State {
    /// An unread agent with background work is in both of those states; an
    /// idle or a parked one is only in `Background`.
    fn holds(self, status: AgentStatus, background: Background) -> bool {
        let parked = status != AgentStatus::Blocked && background.takes_slot(status);
        match self {
            Self::Blocked => status == AgentStatus::Blocked,
            Self::Working => status == AgentStatus::Working && !parked,
            Self::Done => status == AgentStatus::Done,
            Self::Idle => status == AgentStatus::Idle && !parked,
            Self::Background => parked,
        }
    }
}

/// The states a query asks for: any of `wanted`, none of `unwanted`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct StateWords {
    wanted: Vec<State>,
    unwanted: Vec<State>,
}

/// What follows the `@` of `word`, and whether a `!` negates it.
fn marked(word: &str) -> Option<(bool, String)> {
    let (negated, word) = match word.strip_prefix('!') {
        Some(word) => (true, word),
        None => (false, word),
    };
    Some((negated, word.strip_prefix('@')?.to_lowercase()))
}

fn named(start: &str) -> Option<(&'static str, State)> {
    NAMES.into_iter().find(|(name, _)| name.starts_with(start))
}

impl StateWords {
    /// The states of `query` and its other words. A lone `@` asks for nothing
    /// yet, and an unknown word after `@` is text.
    pub(super) fn split(query: &str) -> (Self, String) {
        let mut states = Self::default();
        let mut text = Vec::new();
        for word in query.split_whitespace() {
            match marked(word) {
                Some((_, start)) if start.is_empty() => {}
                Some((negated, start)) => match named(&start) {
                    Some((_, state)) if negated => states.unwanted.push(state),
                    Some((_, state)) => states.wanted.push(state),
                    None => text.push(word),
                },
                None => text.push(word),
            }
        }
        (states, text.join(" "))
    }

    pub(super) fn any(&self) -> bool {
        !self.wanted.is_empty() || !self.unwanted.is_empty()
    }

    /// Whether an agent is in a state the query asks for.
    pub(super) fn admit(&self, status: AgentStatus, background: Background) -> bool {
        let holds = |state: &State| state.holds(status, background);
        (self.wanted.is_empty() || self.wanted.iter().any(holds))
            && !self.unwanted.iter().any(holds)
    }
}

/// The dim text after the caret: the rest of the state being typed, or the
/// choices after a lone `@`.
pub(super) fn hint(query: &str) -> Option<&'static str> {
    if query.ends_with(char::is_whitespace) {
        return None;
    }
    let (_, start) = marked(query.split_whitespace().last()?)?;
    if start.is_empty() {
        return Some(CHOICES);
    }
    let (name, _) = named(&start)?;
    name.get(start.len()..).filter(|rest| !rest.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_word_is_a_start_of_a_name_and_the_rest_is_text() {
        for (query, wanted, unwanted, text) in [
            ("@b", vec![State::Blocked], vec![], ""),
            ("@BA core", vec![State::Background], vec![], "core"),
            ("@bg", vec![State::Background], vec![], ""),
            ("a @w  b", vec![State::Working], vec![], "a b"),
            (
                "@unread @run",
                vec![State::Done, State::Working],
                vec![],
                "",
            ),
            ("!@i", vec![], vec![State::Idle], ""),
            ("@", vec![], vec![], ""),
            ("@a620c06 working", vec![], vec![], "@a620c06 working"),
            ("ac@host !x", vec![], vec![], "ac@host !x"),
        ] {
            let expected = (StateWords { wanted, unwanted }, text.to_owned());
            assert_eq!(StateWords::split(query), expected, "{query:?}");
        }
    }

    #[test]
    fn an_agent_with_background_work_is_not_idle_but_can_be_unread() {
        let none = Background::default();
        let shells = Background {
            work: false,
            count: 2,
        };
        let held = Background::from(true);
        for (query, status, background, expected) in [
            ("@i", AgentStatus::Idle, none, true),
            ("@i", AgentStatus::Idle, shells, false),
            ("@bg", AgentStatus::Idle, shells, true),
            ("@d", AgentStatus::Done, shells, true),
            ("@bg", AgentStatus::Done, shells, true),
            ("@w", AgentStatus::Working, shells, true),
            ("@bg", AgentStatus::Working, shells, false),
            ("@w", AgentStatus::Working, held, false),
            ("@bg", AgentStatus::Working, held, true),
            ("@bg", AgentStatus::Blocked, shells, false),
            ("@b @d", AgentStatus::Done, none, true),
            ("@b @d", AgentStatus::Idle, none, false),
            ("!@i !@d", AgentStatus::Blocked, none, true),
            ("!@i !@d", AgentStatus::Done, none, false),
        ] {
            let (states, _) = StateWords::split(query);
            assert_eq!(
                states.admit(status, background),
                expected,
                "{query} {status:?}"
            );
        }
    }

    #[test]
    fn the_hint_ends_the_word_that_is_typed() {
        for (query, expected) in [
            ("core @", Some(CHOICES)),
            ("@w", Some("orking")),
            ("!@ba", Some("ckground")),
            ("@working", None),
            ("@w ", None),
            ("@zz", None),
            ("w", None),
            ("", None),
        ] {
            assert_eq!(hint(query), expected, "{query:?}");
        }
    }
}
