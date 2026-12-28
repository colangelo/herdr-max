//! Whether an agent that is back is one the window knew before (fork issue 630).
//!
//! Nothing here acts on the answer. The rules are strict: a wrong match would
//! make a person type into the wrong agent, and no match only leaves a row.

use super::*;
use crate::protocol::{ClientAgentConversation, ClientShellAgent};

/// The name the agent was given. `None` when its terminal title stands in for
/// one. A server that does not say which it is sends both, and they are equal.
pub(super) fn own_name<'a>(
    snapshot: &ClientShellSnapshot,
    agent: &'a ClientShellAgent,
) -> Option<&'a str> {
    let identities = snapshot.resource_facts.as_ref();
    let identity =
        identities.and_then(|facts| facts.agent_identities.as_ref()?.get(&agent.pane_id));
    let name = agent.name.as_deref()?;
    let is_title = identity
        .and_then(|identity| identity.name_is_title)
        .unwrap_or_else(|| agent.terminal_title_stripped.as_deref() == Some(name));
    (!is_title).then_some(name)
}

/// What tells one agent from another.
#[derive(Clone, Copy, Debug)]
pub(super) struct AgentTraits<'a> {
    machine: &'a ClientEndpointId,
    pane_id: &'a str,
    /// The pane's stable key. A server from before the fact sends none.
    pane_key: Option<&'a str>,
    conversation: Option<&'a ClientAgentConversation>,
    /// The program: `claude`, `codex`.
    kind: Option<&'a str>,
    /// The name it was given.
    name: Option<&'a str>,
    folder: Option<&'a str>,
}

impl<'a> AgentTraits<'a> {
    pub(super) fn of(
        machine: &'a ClientEndpointId,
        snapshot: &'a ClientShellSnapshot,
        agent: &'a ClientShellAgent,
    ) -> Self {
        let identity = snapshot
            .resource_facts
            .as_ref()
            .and_then(|facts| facts.agent_identities.as_ref())
            .and_then(|identities| identities.get(&agent.pane_id));
        let pane = snapshot
            .panes
            .iter()
            .find(|pane| pane.pane_id == agent.pane_id);
        Self {
            machine,
            pane_id: &agent.pane_id,
            pane_key: identity.and_then(|identity| identity.pane_key.as_deref()),
            conversation: identity.and_then(|identity| identity.conversation.as_ref()),
            kind: agent.agent.as_deref(),
            name: agent.name.as_deref(),
            folder: pane.and_then(|pane| pane.cwd.as_deref()),
        }
    }

    /// What the window kept of an agent.
    pub(super) fn saved(
        machine: &'a ClientEndpointId,
        agent: &'a super::remembered::SavedAgent,
    ) -> Self {
        Self {
            machine,
            pane_id: &agent.pane,
            pane_key: agent.pane_key.as_deref(),
            conversation: agent.conversation.as_ref(),
            kind: agent.kind.as_deref(),
            name: agent.name.as_deref(),
            folder: agent.folder.as_deref(),
        }
    }

    /// The same pane, by its key. Without a key on both sides, by its id on the
    /// same machine when the same program runs in it.
    fn same_pane(&self, other: &Self) -> bool {
        match (self.pane_key, other.pane_key) {
            (Some(key), Some(other)) => key == other,
            _ => {
                self.machine == other.machine
                    && self.pane_id == other.pane_id
                    && self.kind.is_some()
                    && self.kind == other.kind
            }
        }
    }

    fn same_conversation(&self, other: &Self) -> bool {
        self.conversation.is_some() && self.conversation == other.conversation
    }

    fn same_name_and_folder(&self, other: &Self) -> bool {
        self.machine == other.machine
            && self.name.is_some()
            && self.name == other.name
            && self.folder.is_some()
            && self.folder == other.folder
    }

    /// Two programs known to differ are never one agent, not even in one pane.
    fn other_program(&self, other: &Self) -> bool {
        self.kind
            .zip(other.kind)
            .is_some_and(|(kind, other)| kind != other)
    }
}

/// The place in `candidates` of the agent that `known` is now. The first rule
/// that finds any decides, and only when it finds exactly one.
pub(super) fn same_agent(known: &AgentTraits<'_>, candidates: &[AgentTraits<'_>]) -> Option<usize> {
    let rules: [fn(&AgentTraits<'_>, &AgentTraits<'_>) -> bool; 3] = [
        |known, other| known.same_pane(other),
        |known, other| known.same_conversation(other),
        |known, other| known.same_name_and_folder(other),
    ];
    for rule in rules {
        let mut found = candidates
            .iter()
            .enumerate()
            .filter(|(_, other)| !known.other_program(other) && rule(known, other))
            .map(|(at, _)| at);
        if let Some(at) = found.next() {
            return found.next().is_none().then_some(at);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::endpoint::ProfileId;

    fn talk(reference: &str) -> ClientAgentConversation {
        ClientAgentConversation {
            agent: "claude".into(),
            reference: reference.into(),
        }
    }

    fn agent<'a>(machine: &'a ClientEndpointId, pane_id: &'a str) -> AgentTraits<'a> {
        AgentTraits {
            machine,
            pane_id,
            pane_key: None,
            conversation: None,
            kind: Some("claude"),
            name: None,
            folder: None,
        }
    }

    #[test]
    fn a_title_is_no_name_of_its_own() {
        let mut snapshot = super::super::tests::background_order::machine(
            "boot",
            &[("pane", crate::api::schema::AgentStatus::Idle, 1)],
            "",
        );
        let own = |snapshot: &ClientShellSnapshot| {
            own_name(snapshot, &snapshot.agents[0]).map(str::to_owned)
        };
        snapshot.agents[0].name = Some("reviewer".into());
        assert_eq!(own(&snapshot).as_deref(), Some("reviewer"));
        // A server that does not say it: the two are the same text.
        snapshot.agents[0].terminal_title_stripped = Some("reviewer".into());
        assert_eq!(own(&snapshot), None);
        for (name_is_title, expected) in [(true, None), (false, Some("reviewer"))] {
            let identity = crate::protocol::ClientAgentIdentity {
                name_is_title: Some(name_is_title),
                ..Default::default()
            };
            let facts = snapshot.resource_facts.get_or_insert_default();
            facts.agent_identities = Some([("pane".to_owned(), identity)].into());
            assert_eq!(own(&snapshot).as_deref(), expected);
        }
    }

    const HERE: ClientEndpointId = ClientEndpointId::Local;

    #[test]
    fn the_pane_key_decides_before_the_conversation_and_the_name() {
        let (one, two) = (talk("one"), talk("two"));
        let known = AgentTraits {
            pane_key: Some("key"),
            conversation: Some(&one),
            name: Some("reviewer"),
            folder: Some("/work"),
            ..agent(&HERE, "p1")
        };
        let candidates = [
            AgentTraits {
                pane_key: Some("other"),
                conversation: Some(&one),
                name: Some("reviewer"),
                folder: Some("/work"),
                ..agent(&HERE, "p1")
            },
            AgentTraits {
                pane_key: Some("key"),
                conversation: Some(&two),
                ..agent(&HERE, "p7")
            },
        ];
        assert_eq!(same_agent(&known, &candidates), Some(1));
        // Without that pane, the conversation: resumed in another one.
        assert_eq!(same_agent(&known, &candidates[..1]), Some(0));
    }

    #[test]
    fn a_new_conversation_of_a_named_agent_matches_by_name_and_folder() {
        let one = talk("one");
        let known = AgentTraits {
            pane_key: Some("key"),
            conversation: Some(&one),
            name: Some("reviewer"),
            folder: Some("/work"),
            ..agent(&HERE, "p1")
        };
        let new = AgentTraits {
            pane_key: Some("new"),
            name: Some("reviewer"),
            folder: Some("/work"),
            ..agent(&HERE, "p2")
        };
        let elsewhere = AgentTraits {
            folder: Some("/other"),
            ..new
        };
        let id = ProfileId::parse("0123456789abcdef0123456789abcdef").expect("id");
        let far = ClientEndpointId::Ssh(id);
        let other_machine = AgentTraits {
            machine: &far,
            ..new
        };
        assert_eq!(same_agent(&known, &[elsewhere, new]), Some(1));
        assert_eq!(same_agent(&known, &[elsewhere, other_machine]), None);
        // A name alone, or a folder alone, says nothing.
        let nameless = AgentTraits {
            name: None,
            ..known
        };
        assert_eq!(
            same_agent(&nameless, &[AgentTraits { name: None, ..new }]),
            None
        );
    }

    #[test]
    fn two_candidates_are_no_match_and_no_later_rule_is_asked() {
        let one = talk("one");
        let known = AgentTraits {
            conversation: Some(&one),
            name: Some("reviewer"),
            folder: Some("/work"),
            pane_key: Some("gone"),
            ..agent(&HERE, "p1")
        };
        let resumed = AgentTraits {
            conversation: Some(&one),
            pane_key: Some("a"),
            ..agent(&HERE, "p2")
        };
        let twice = AgentTraits {
            pane_key: Some("b"),
            name: Some("reviewer"),
            folder: Some("/work"),
            ..resumed
        };
        assert_eq!(same_agent(&known, &[resumed, twice]), None);
        assert_eq!(same_agent(&known, &[]), None);
    }

    #[test]
    fn a_server_without_the_fact_matches_by_pane_id_and_program() {
        let known = agent(&HERE, "p1");
        assert_eq!(
            same_agent(&known, &[agent(&HERE, "p2"), agent(&HERE, "p1")]),
            Some(1)
        );
        // The server learned the fact while it was away.
        let updated = AgentTraits {
            pane_key: Some("key"),
            ..agent(&HERE, "p1")
        };
        assert_eq!(same_agent(&known, &[updated]), Some(0));
        let codex = AgentTraits {
            kind: Some("codex"),
            ..agent(&HERE, "p1")
        };
        assert_eq!(same_agent(&known, &[codex]), None);
        let unknown = AgentTraits {
            kind: None,
            ..agent(&HERE, "p1")
        };
        assert_eq!(same_agent(&unknown, &[unknown]), None);
    }

    #[test]
    fn another_program_in_the_same_pane_is_another_agent() {
        let known = AgentTraits {
            pane_key: Some("key"),
            ..agent(&HERE, "p1")
        };
        let codex = AgentTraits {
            kind: Some("codex"),
            ..known
        };
        assert_eq!(same_agent(&known, &[codex]), None);
        // Not known yet: the pane is enough.
        let starting = AgentTraits {
            kind: None,
            ..known
        };
        assert_eq!(same_agent(&known, &[starting]), Some(0));
    }
}
