//! The view of the agents list that a script set (`agent.view.set`), as the client
//! applies it across machines.

use super::list_order::{Lists, Machine};
use super::*;
use crate::protocol::ClientShellAgent;

/// Whether a view that a script set (`agent.view.set`) decides the order of the
/// agents list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewOrder {
    /// The agents have an order that no other sort may change.
    Fixed,
    /// The list sorts as the user set it.
    Open,
}

/// Every agent that a script's view lets through, in the order it gives them, or
/// else in the order of the machines and their snapshots.
///
/// One machine sends its agents in the order of its view. Across machines the
/// client applies the view of the active one to all of them.
pub(super) fn agents_in_view<'a>(
    lists: &Lists<'a>,
) -> (Vec<(Machine<'a>, &'a ClientShellAgent)>, ViewOrder) {
    let endpoints = lists.endpoints;
    let active = endpoints
        .iter()
        .position(|endpoint| &endpoint.endpoint_id == lists.active_endpoint_id);
    let view = active
        .filter(|_| lists.shown.is_none())
        .and_then(|active| active_view(&endpoints[active]));
    let Some(view) = view else {
        let agents = lists.machines().flat_map(|machine| {
            let agents = agents_as_sent(machine.snapshot).into_iter();
            agents.map(move |agent| (machine, agent))
        });
        let sent = lists.shown;
        let order = if sent.is_some_and(|snapshot| snapshot.agent_view_label.is_some()) {
            ViewOrder::Fixed
        } else {
            ViewOrder::Open
        };
        return (agents.collect(), order);
    };

    let agents = lists.machines().flat_map(|machine| {
        let agents = machine.snapshot.agents.iter();
        agents.map(move |agent| (machine, agent))
    });
    let mut agents = agents.collect::<Vec<_>>();
    let Some(view) = view else {
        return (agents, ViewOrder::Open);
    };
    let entry = |(machine, agent): &(Machine<'a>, &'a ClientShellAgent)| {
        ClientAgentViewEntry::of(&endpoints[machine.index], *machine, agent)
    };
    let context = active.and_then(|index| lists.machine(index)).map(
        |Machine {
             index, snapshot, ..
         }| crate::agent_view_eval::AgentViewContext {
            scope: index,
            workspace_id: snapshot.focused_workspace_id.clone(),
            tab_id: snapshot.focused_tab_id.clone(),
        },
    );
    if let (Some(context), Some(filter)) = (context.as_ref(), view.filter.as_ref()) {
        agents.retain(|row| crate::agent_view_eval::matches_filter(context, &entry(row), filter));
    }
    if view.sort.is_empty() {
        return (agents, ViewOrder::Open);
    }
    agents.sort_by(|left, right| {
        crate::agent_view_eval::compare_entries(&entry(left), &entry(right), &view.sort)
    });
    (agents, ViewOrder::Fixed)
}

/// The view the client applies for its active machine: `Some(None)` when it has
/// none, `None` when the client does not know it.
fn active_view(
    endpoint: &ClientShellEndpoint,
) -> Option<Option<&crate::api::schema::AgentViewSetParams>> {
    if !endpoint.agent_view_projection_supported {
        return None;
    }
    match ClientShellState::endpoint_agent_view(endpoint) {
        Some(view) => view.as_ref().ok().map(Option::as_ref),
        None => endpoint
            .snapshot
            .as_deref()
            .is_some_and(|snapshot| snapshot.agent_view_label.is_none())
            .then_some(None),
    }
}

/// The agents of one machine: those of its view in the order of that, or all.
fn agents_as_sent(snapshot: &ClientShellSnapshot) -> Vec<&ClientShellAgent> {
    if snapshot.agent_view_label.is_none() {
        return snapshot.agents.iter().collect();
    }
    let agent = |id: &String| snapshot.agents.iter().find(|agent| &agent.pane_id == id);
    snapshot.agent_order.iter().filter_map(agent).collect()
}

struct ClientAgentViewEntry<'a> {
    endpoint_index: usize,
    snapshot: &'a ClientShellSnapshot,
    agent: &'a ClientShellAgent,
    seen: bool,
}

impl<'a> ClientAgentViewEntry<'a> {
    fn of(
        endpoint: &ClientShellEndpoint,
        machine: Machine<'a>,
        agent: &'a ClientShellAgent,
    ) -> Self {
        Self {
            endpoint_index: machine.index,
            snapshot: machine.snapshot,
            agent,
            seen: endpoint.agent_presentation.seen(agent),
        }
    }
}

impl crate::agent_view_eval::AgentViewEntry for ClientAgentViewEntry<'_> {
    fn scope(&self) -> usize {
        self.endpoint_index
    }

    fn status(&self) -> &'static str {
        status_text(self.agent.agent_status)
    }

    fn workspace_id(&self) -> Option<std::borrow::Cow<'_, str>> {
        Some(std::borrow::Cow::Borrowed(&self.agent.workspace_id))
    }

    fn tab_id(&self) -> Option<std::borrow::Cow<'_, str>> {
        Some(std::borrow::Cow::Borrowed(&self.agent.tab_id))
    }

    fn pane_id(&self) -> Option<std::borrow::Cow<'_, str>> {
        Some(std::borrow::Cow::Borrowed(&self.agent.pane_id))
    }

    fn agent(&self) -> Option<&str> {
        self.agent.agent.as_deref()
    }

    fn seen(&self) -> bool {
        self.seen
    }

    fn state_change_seq(&self) -> Option<u64> {
        Some(self.agent.state_change_seq)
    }

    fn token(&self, token: &str) -> Option<&str> {
        self.agent
            .tokens
            .iter()
            .find(|(name, _)| name == token)
            .map(|(_, value)| value.as_str())
    }

    fn workspace_order(&self) -> Option<u64> {
        self.snapshot
            .workspaces
            .iter()
            .position(|workspace| workspace.workspace_id == self.agent.workspace_id)
            .map(|index| index as u64)
    }

    fn tab_order(&self) -> Option<u64> {
        self.snapshot
            .tabs
            .iter()
            .find(|tab| tab.tab_id == self.agent.tab_id)
            .map(|tab| tab.number as u64)
    }

    fn pane_order(&self) -> Option<u64> {
        let suffix = self
            .agent
            .pane_id
            .strip_prefix(&self.agent.workspace_id)?
            .strip_prefix(":p")?;
        crate::workspace::decode_public_number(suffix).map(|number| number as u64)
    }

    fn attention(&self) -> u64 {
        u64::from(status_priority(self.agent.agent_status))
    }
}
