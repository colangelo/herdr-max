//! The last pane of each superspace. A key, a click on a line of the header, the
//! picker and a result of the search all go there, so that the lists and the open
//! pane are of the same superspace (fork issue 704).

use super::super::ghosts::Presence;
use super::super::last_pane::ShownPane;
use super::super::list_order::Lists;
use super::super::move_picker::pane_display_label;
use super::*;
use crate::input::KeybindAction;

/// The name of a superspace, or `None` for `all`. A place can be another one after
/// the configuration was read again.
pub(in crate::client::shell) type Choice = Option<String>;

/// A pane that was open in a superspace.
#[derive(Clone, Debug)]
struct OpenPane {
    pane: ShownPane,
    /// Finds it again when its server is a new one.
    key: Option<String>,
    name: String,
}

#[derive(Default)]
pub(in crate::client::shell) struct SuperspacePanes {
    last: HashMap<Choice, OpenPane>,
    /// The superspace that was chosen before this one.
    before: Option<Choice>,
    /// A key asked for another pane that is not open yet. The one that still shows
    /// is not of this superspace.
    on_the_way: bool,
}

impl SuperspacePanes {
    /// A superspace has another name.
    pub(super) fn rename(&mut self, old: &str, new: &str) {
        let (old, new) = (Some(old.to_owned()), Some(new.to_owned()));
        if let Some(pane) = self.last.remove(&old) {
            self.last.insert(new.clone(), pane);
        }
        if self.before.as_ref() == Some(&old) {
            self.before = Some(new);
        }
    }

    pub(super) fn forget(&mut self, name: &str) {
        self.last.remove(&Some(name.to_owned()));
        self.before
            .take_if(|before| before.as_deref() == Some(name));
    }
}

/// Where the last pane of a superspace is now.
enum Last {
    Here(ClientEndpointId, String),
    /// Its machine does not answer.
    Away,
    /// It is closed, or not in this superspace any more.
    Gone,
}

impl Superspaces {
    /// `None` when the superspace is not there now.
    pub(in crate::client::shell) fn place_of(&self, choice: &Choice) -> Option<Option<usize>> {
        let Some(name) = choice else {
            return Some(None);
        };
        let place = self.list.iter().position(|known| &known.name == name)?;
        Some(Some(place))
    }

    pub(in crate::client::shell) fn choice_at(&self, place: Option<usize>) -> Choice {
        Some(self.list.get(place?)?.name.clone())
    }

    /// The one next to the chosen one, `all` being the first. After the last one it
    /// starts again.
    fn beside(&self, forward: bool) -> Option<usize> {
        let of = self.list.len() + 1;
        let at = self.chosen().map_or(0, |place| place + 1);
        let next = (at + if forward { 1 } else { of - 1 }) % of;
        next.checked_sub(1)
    }

    /// `all`, then every other one. Nothing without any.
    pub(in crate::client::shell) fn places(&self) -> impl Iterator<Item = Option<usize>> {
        let all = (!self.list.is_empty()).then_some(None);
        all.into_iter().chain((0..self.list.len()).map(Some))
    }
}

impl ClientShellState {
    /// Runs `action` when it is about superspaces.
    pub(in crate::client::shell) fn superspace_action(
        &mut self,
        action: KeybindAction,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !is_superspace_action(action) {
            return false;
        }
        let superspaces = &self.config.superspaces;
        if superspaces.list.is_empty() {
            let text = if superspaces.on {
                "There is one for each machine, when there are several. \"new group\" in the menu at the bottom of the sidebar makes one of your folders."
            } else {
                "Set ui.superspaces to true to use them."
            };
            outcome.repaint |= self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                "superspaces",
                "No superspaces",
                text,
            );
            return true;
        }
        let place = match action {
            KeybindAction::SuperspacePicker => {
                self.open_superspace_picker(outcome);
                return true;
            }
            KeybindAction::PreviousSuperspace => superspaces.beside(false),
            KeybindAction::NextSuperspace => superspaces.beside(true),
            KeybindAction::SwitchSuperspace(place) if place < superspaces.list.len() => Some(place),
            KeybindAction::SwitchSuperspaceAll => None,
            _ => return true,
        };
        self.go_to_superspace(place, outcome);
        true
    }

    /// The superspace that was chosen before, while it is there.
    pub(in crate::client::shell) fn superspace_before(&self) -> Option<Choice> {
        let before = self.superspace_panes.before.as_ref()?;
        self.config.superspaces.place_of(before)?;
        Some(before.clone())
    }

    /// Chooses the superspace at `place`, or `all`, and opens the pane that was last
    /// open in it. Without one, an open pane that it holds stays, or else its first
    /// agent on a machine that is online opens.
    pub(in crate::client::shell) fn go_to_superspace(
        &mut self,
        place: Option<usize>,
        outcome: &mut ClientShellInput,
    ) {
        // The key before this one can still be on its way to another pane.
        let moving = self.superspace_panes.on_the_way;
        self.choose_superspace(place, outcome);
        let choice = self.config.superspaces.choice_at(place);
        let last = self.superspace_panes.last.get(&choice).cloned();
        let away = match last.map(|last| (self.find_last_pane(&last, place), last.name)) {
            Some((Last::Here(endpoint_id, pane_id), _)) => {
                let target = ClientEndpointFocusTarget::Pane(pane_id);
                return self.open_in_superspace(endpoint_id, target, moving, outcome);
            }
            Some((Last::Away, name)) => Some(name),
            Some((Last::Gone, _)) | None => None,
        };
        let open = self.shown_panes.now.clone();
        let open = open.filter(|_| self.open_pane_is_in(place));
        let first = match &open {
            Some(_) => None,
            None => self.first_in_superspace(place),
        };
        let nothing = open.is_none() && first.is_none();
        if let Some(away) = away {
            let instead = match &first {
                Some((.., name)) => format!("Its machine does not answer. {name} is open instead."),
                None => "Its machine does not answer. The open pane stays.".to_owned(),
            };
            let title = format!("{away} is away");
            outcome.repaint |= self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                "superspace_pane_away",
                title,
                instead,
            );
        } else if nothing {
            let title = format!(
                "Nothing to open in {}",
                self.config.superspaces.title(place)
            );
            outcome.repaint |= self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                "superspace_pane_away",
                title,
                "It is empty, or its machine does not answer. The open pane stays.",
            );
        }
        if let Some((endpoint_id, target, _)) = first {
            self.open_in_superspace(endpoint_id, target, moving, outcome);
        } else if let Some(open) = open.filter(|_| moving) {
            let target = ClientEndpointFocusTarget::Pane(open.pane_id);
            self.open_in_superspace(open.endpoint_id, target, moving, outcome);
        }
    }

    /// A pane that is open already is asked for only to stop a change to another one.
    fn open_in_superspace(
        &mut self,
        endpoint_id: ClientEndpointId,
        target: ClientEndpointFocusTarget,
        moving: bool,
        outcome: &mut ClientShellInput,
    ) {
        let open = self.shown_panes.now.as_ref();
        let is_open = open.is_some_and(|open| {
            matches!(&target, ClientEndpointFocusTarget::Pane(pane_id) if *pane_id == open.pane_id)
                && open.endpoint_id == endpoint_id
        });
        if moving || !is_open {
            let asked = self.focus_or_activate(endpoint_id, target, outcome);
            self.superspace_panes.on_the_way = asked && !is_open;
        }
    }

    /// After another pane opened.
    pub(in crate::client::shell) fn note_superspace_pane(&mut self) {
        self.superspace_panes.on_the_way = false;
        self.keep_superspace_pane();
    }

    /// Before another superspace is chosen.
    pub(super) fn leave_superspace(&mut self, next: &Choice) {
        self.keep_superspace_pane();
        self.superspace_panes.on_the_way = false;
        let superspaces = &self.config.superspaces;
        let choice = superspaces.choice_at(superspaces.chosen());
        if choice != *next {
            self.superspace_panes.before = Some(choice);
        }
    }

    /// Keeps the open pane as the last one of the chosen superspace, when that holds
    /// it.
    fn keep_superspace_pane(&mut self) {
        let superspaces = &self.config.superspaces;
        let place = superspaces.chosen();
        if superspaces.list.is_empty()
            || self.superspace_panes.on_the_way
            || !self.open_pane_is_in(place)
        {
            return;
        }
        let Some(pane) = self.shown_panes.now.clone() else {
            return;
        };
        let snapshot = self.superspace_machine(&pane.endpoint_id);
        let snapshot = snapshot.and_then(|endpoint| endpoint.snapshot.as_deref());
        let Some(snapshot) = snapshot else {
            return;
        };
        let mut panes = snapshot.panes.iter();
        let Some(shown) = panes.find(|shown| shown.pane_id == pane.pane_id) else {
            return;
        };
        let last = OpenPane {
            key: pane_key(snapshot, &pane.pane_id).map(str::to_owned),
            name: short_name(snapshot, shown),
            pane,
        };
        let choice = superspaces.choice_at(place);
        self.superspace_panes.last.insert(choice, last);
    }

    fn superspace_machine(&self, id: &ClientEndpointId) -> Option<&ClientShellEndpoint> {
        let mut endpoints = self.endpoints.iter();
        endpoints.find(|endpoint| &endpoint.endpoint_id == id)
    }

    fn open_pane_is_in(&self, place: Option<usize>) -> bool {
        let Some(open) = self.shown_panes.now.as_ref() else {
            return false;
        };
        let endpoint = self.superspace_machine(&open.endpoint_id);
        endpoint.is_some_and(|endpoint| endpoint.holds_pane(place, &open.pane_id))
    }

    fn find_last_pane(&self, last: &OpenPane, place: Option<usize>) -> Last {
        let Some(endpoint) = self.superspace_machine(&last.pane.endpoint_id) else {
            return Last::Gone;
        };
        if endpoint.presence() != Presence::Online {
            return Last::Away;
        }
        let Some(snapshot) = endpoint.snapshot.as_deref() else {
            return Last::Away;
        };
        let mut panes = snapshot.panes.iter();
        let found = if snapshot.boot_id == last.pane.boot_id {
            panes.find(|pane| pane.pane_id == last.pane.pane_id)
        } else {
            let key = last.key.as_deref();
            panes.find(|pane| key.is_some() && pane_key(snapshot, &pane.pane_id) == key)
        };
        match found.filter(|pane| endpoint.holds_pane(place, &pane.pane_id)) {
            Some(pane) => Last::Here(endpoint.endpoint_id.clone(), pane.pane_id.clone()),
            None => Last::Gone,
        }
    }

    /// The first agent of the list that is online, or else the first space, and its
    /// name.
    fn first_in_superspace(
        &self,
        place: Option<usize>,
    ) -> Option<(ClientEndpointId, ClientEndpointFocusTarget, String)> {
        let lists = Lists {
            fold: super::super::agent_fold::Fold::Off,
            stopped: super::super::agent_fold::Fold::Off,
            superspace: place,
            ..self.lists()
        };
        if let Some(row) = lists.reachable_agents().into_iter().next() {
            let id = row.agent.pane_id.clone();
            let mut panes = row.machine.snapshot.panes.iter();
            let pane = panes.find(|pane| pane.pane_id == id);
            let name = pane.map(|pane| short_name(row.machine.snapshot, pane));
            let endpoint = &self.endpoints[row.machine.index];
            return Some((
                endpoint.endpoint_id.clone(),
                ClientEndpointFocusTarget::Pane(id),
                name.unwrap_or_else(|| "its first agent".to_owned()),
            ));
        }
        // The space with number 0 and the head of a group are listed without being
        // members.
        let row = lists.reachable_spaces().into_iter().find(|row| {
            let held = self.endpoints[row.machine.index].held(place);
            held.is_none_or(|held| held.space(&row.workspace().workspace_id))
        })?;
        let space = row.workspace();
        Some((
            self.endpoints[row.machine.index].endpoint_id.clone(),
            ClientEndpointFocusTarget::Workspace(space.workspace_id.clone()),
            space.label.clone(),
        ))
    }
}

impl ClientShellEndpoint {
    /// Whether the superspace at `place` holds this pane: as an agent, or else with
    /// its space.
    fn holds_pane(&self, place: Option<usize>, pane_id: &str) -> bool {
        let Some(held) = self.held(place) else {
            return true;
        };
        if self.members.agents.contains_key(pane_id) {
            return held.agent(pane_id);
        }
        let panes = self
            .snapshot
            .as_deref()
            .map(|snapshot| snapshot.panes.iter());
        let pane = panes.and_then(|mut panes| panes.find(|pane| pane.pane_id == pane_id));
        pane.is_some_and(|pane| held.space(&pane.workspace_id))
    }
}

/// Its name for a notice. The title of a program can be as long as it likes.
fn short_name(snapshot: &ClientShellSnapshot, pane: &crate::protocol::ClientShellPane) -> String {
    let name = pane_display_label(snapshot, pane);
    crate::ui::text::truncate_end(&name, 40)
}

fn pane_key<'a>(snapshot: &'a ClientShellSnapshot, pane_id: &str) -> Option<&'a str> {
    let facts = snapshot.resource_facts.as_ref()?;
    let identity = facts.agent_identities.as_ref()?.get(pane_id)?;
    identity.pane_key.as_deref()
}

/// Whether the key of `action` is one for superspaces. Without any it is the pane's.
pub(in crate::client::shell) fn is_superspace_action(action: KeybindAction) -> bool {
    matches!(
        action,
        KeybindAction::SuperspacePicker
            | KeybindAction::PreviousSuperspace
            | KeybindAction::NextSuperspace
            | KeybindAction::SwitchSuperspace(_)
            | KeybindAction::SwitchSuperspaceAll
    )
}
