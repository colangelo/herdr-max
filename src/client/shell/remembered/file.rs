//! The file with the last known spaces and agents of the machines, and the agents
//! that stopped there (fork issue 630).
//!
//! It holds names, folders, states and ids, and nothing a program printed: no
//! titles, no tokens, no picture. Another machine sent what is in it, so every
//! text is cleaned and bounded on its way in and again on its way out.

use std::collections::{BTreeMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::super::agent_identity::own_name;
use super::super::change_times::ChangeTimes;
use super::super::*;
use super::Remembered;
use crate::api::schema::AgentStatus;
use crate::protocol::{
    ClientAgentConversation, ClientAgentIdentity, ClientShellAgent, ClientShellPane,
    ClientShellResourceFacts, ClientShellTab, ClientShellWorktree, ClientWorkspaceAppearance,
};
use crate::tasks::clean;

const VERSION: u64 = 1;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MACHINES: usize = 64;
/// Of spaces, and of agents, per machine.
const MAX_ROWS: usize = 500;
/// In characters.
const MAX_NAME: usize = 120;
/// In bytes. A folder is one too: it tells agents apart.
const MAX_ID: usize = 1024;

/// The machines by [`ClientEndpointId::storage_key`].
pub(in crate::client::shell) type Machines = BTreeMap<String, SavedMachine>;

pub(super) enum Found {
    /// Empty when there is no file, or none that can be read.
    Machines(Machines),
    /// A later herdr wrote it. It is not ours to replace.
    Newer,
}

#[derive(Deserialize)]
struct Versioned {
    version: u64,
}

#[derive(Deserialize, Serialize)]
struct Saved<T> {
    version: u64,
    machines: T,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(in crate::client::shell) struct SavedMachine {
    /// In unix seconds of this computer.
    pub(in crate::client::shell) last_seen: u64,
    pub(in crate::client::shell) members: Members,
    /// Under `ui.ghosts = "all"`. A herdr from before it leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(in crate::client::shell) stopped: Vec<SavedStopped>,
}

/// An agent that stopped, as it was.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(in crate::client::shell) struct SavedStopped {
    /// In unix seconds.
    pub(in crate::client::shell) since: u64,
    /// Its pane is gone too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(in crate::client::shell) pane_gone: bool,
    pub(in crate::client::shell) agent: SavedAgent,
    pub(in crate::client::shell) space: SavedSpace,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(in crate::client::shell) struct Members {
    pub(in crate::client::shell) boot: String,
    /// Its server sorts the spaces by state.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(in crate::client::shell) by_state: bool,
    pub(in crate::client::shell) spaces: Vec<SavedSpace>,
    pub(in crate::client::shell) agents: Vec<SavedAgent>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(in crate::client::shell) struct SavedSpace {
    pub(in crate::client::shell) id: String,
    name: String,
    /// The user gave the name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    named: bool,
    /// The name a linked worktree shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<SavedGroup>,
    state: AgentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pin: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct SavedGroup {
    key: String,
    name: String,
    linked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(in crate::client::shell) struct SavedAgent {
    pub(in crate::client::shell) pane: String,
    pub(in crate::client::shell) space: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::client::shell) name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::client::shell) kind: Option<String>,
    /// The names the user gave its tab and its pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tab_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pane_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::client::shell) folder: Option<String>,
    /// The repository that the folder is a linked worktree of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    pub(in crate::client::shell) state: AgentStatus,
    /// It waits for work it left running, and how much of that there is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(in crate::client::shell) waits: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::client::shell) running: Option<u8>,
    /// The number of its last change, and when that was in unix ms.
    change: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::client::shell) changed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::client::shell) pin: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::client::shell) pane_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::client::shell) conversation: Option<ClientAgentConversation>,
    /// When a window saw it first, in unix seconds. Under `ui.ghosts = "all"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::client::shell) first_seen: Option<u64>,
}

/// The file that goes with a chrome preferences file.
pub(super) fn path_beside(preferences: &Path) -> PathBuf {
    preferences.with_extension("machines.json")
}

pub(super) fn load(path: &Path) -> Found {
    let text = read(path).unwrap_or_default();
    let version = serde_json::from_str::<Versioned>(&text).map(|file| file.version);
    let machines = match version {
        Ok(version) if version > VERSION => return Found::Newer,
        Ok(VERSION) => serde_json::from_str::<Saved<Machines>>(&text)
            .map(|file| file.machines)
            .unwrap_or_default(),
        _ => Machines::new(),
    };
    let machines = machines.into_iter().take(MAX_MACHINES);
    Found::Machines(
        machines
            .map(|(key, mut machine)| {
                machine.members = machine.members.cleaned();
                machine
                    .stopped
                    .retain_mut(|stopped| stopped.agent.clean() && stopped.space.clean());
                machine.stopped.truncate(MAX_ROWS);
                (key, machine)
            })
            .collect(),
    )
}

fn read(path: &Path) -> Option<String> {
    let mut text = String::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(MAX_BYTES).read_to_string(&mut text).ok()?;
    Some(text)
}

pub(super) fn store(path: &Path, machines: &Machines) -> Result<(), String> {
    let file = Saved {
        version: VERSION,
        machines,
    };
    super::super::preferences::replace_state_file(path, &file)
}

/// A name as it may be kept and drawn.
fn name(text: &str) -> Option<String> {
    let (text, _) = clean(text, MAX_NAME);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// An id is kept as it is or not at all.
fn is_id(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_ID && !text.chars().any(char::is_control)
}

fn clean_name(text: &mut Option<String>) {
    *text = text.as_deref().and_then(name);
}

impl Members {
    pub(in crate::client::shell) fn of(
        snapshot: &ClientShellSnapshot,
        changed: &ChangeTimes,
    ) -> Self {
        let none = ClientShellResourceFacts::default();
        let facts = snapshot.resource_facts.as_ref().unwrap_or(&none);
        let space = |space: &ClientShellWorkspace| {
            let id = &space.workspace_id;
            let look = facts.workspace_appearance.as_ref();
            let look = look.and_then(|looks| looks.get(id));
            let head = facts.workspace_heads.as_ref();
            let head = head.and_then(|heads| heads.get(id));
            SavedSpace {
                id: id.clone(),
                name: space.label.clone(),
                named: space.custom_label,
                branch: head
                    .map(|head| head.label.clone())
                    .or_else(|| space.branch.clone()),
                group: space.worktree.as_ref().map(|worktree| SavedGroup {
                    key: worktree.key.clone(),
                    name: worktree.label.clone(),
                    linked: worktree.is_linked_worktree,
                }),
                state: space.agent_status,
                pin: super::super::pins::workspace_pin(snapshot, id),
                icon: look.and_then(|look| look.glyph.clone()),
                color: look.and_then(|look| look.color.clone()),
            }
        };
        let agent = |agent: &ClientShellAgent| {
            let id = &agent.pane_id;
            let identity = facts.agent_identities.as_ref();
            let identity = identity.and_then(|identities| identities.get(id));
            let pane = snapshot.panes.iter().find(|pane| &pane.pane_id == id);
            let mut tabs = snapshot.tabs.iter();
            let tab = tabs.find(|tab| tab.tab_id == agent.tab_id && tab.custom_label);
            SavedAgent {
                pane: id.clone(),
                space: agent.workspace_id.clone(),
                name: own_name(snapshot, agent).map(str::to_owned),
                kind: agent.agent.clone(),
                tab_name: tab.map(|tab| tab.label.clone()),
                pane_name: pane.and_then(|pane| pane.label.clone()),
                folder: pane.and_then(|pane| pane.cwd.clone()),
                repository: pane
                    .and_then(|pane| snapshot.agent_repositories.get(pane.cwd.as_ref()?))
                    .cloned(),
                state: agent.agent_status,
                waits: facts
                    .background_activity
                    .as_ref()
                    .and_then(|panes| panes.get(id))
                    .is_some_and(|waits| *waits),
                running: facts
                    .background_count
                    .as_ref()
                    .and_then(|panes| panes.get(id))
                    .copied(),
                change: agent.state_change_seq,
                changed_at: changed.get(&agent.state_change_seq).copied(),
                pin: super::super::pins::pane_pin(snapshot, id),
                pane_key: identity.and_then(|identity| identity.pane_key.clone()),
                conversation: identity.and_then(|identity| identity.conversation.clone()),
                first_seen: None,
            }
        };
        let sort = facts.workspace_sort.as_deref();
        Self {
            boot: snapshot.boot_id.clone(),
            by_state: sort == Some("priority"),
            spaces: snapshot.workspaces.iter().map(space).collect(),
            agents: snapshot.agents.iter().map(agent).collect(),
        }
        .cleaned()
    }

    fn cleaned(mut self) -> Self {
        self.spaces.retain_mut(SavedSpace::clean);
        self.spaces.truncate(MAX_ROWS);
        let spaces = self.spaces.iter().map(|space| space.id.as_str());
        let spaces = spaces.collect::<HashSet<_>>();
        self.agents
            .retain_mut(|agent| agent.clean() && spaces.contains(agent.space.as_str()));
        self.agents.truncate(MAX_ROWS);
        self
    }
}

impl SavedMachine {
    /// What the rows are made of. Everything the file does not hold is empty.
    pub(in crate::client::shell) fn recall(&self, key: &str) -> Remembered {
        let Members {
            boot,
            by_state,
            spaces,
            agents,
        } = &self.members;
        let seen = i64::try_from(self.last_seen.saturating_mul(1_000)).unwrap_or(i64::MAX);
        let changes = agents.iter().filter(|agent| agent.change > 0);
        let looks = spaces
            .iter()
            .filter(|space| space.icon.is_some() || space.color.is_some());
        let facts = ClientShellResourceFacts {
            workspace_sort: by_state.then(|| "priority".to_owned()),
            workspace_pins: Some(by_id(spaces, |space| Some((&space.id, space.pin?)))),
            pane_pins: Some(by_id(agents, |agent| Some((&agent.pane, agent.pin?)))),
            background_activity: Some(by_id(agents, |agent| Some((&agent.pane, agent.waits)))),
            background_count: Some(by_id(agents, |agent| Some((&agent.pane, agent.running?)))),
            workspace_appearance: Some(by_id(looks, |space| {
                let look = ClientWorkspaceAppearance {
                    glyph: space.icon.clone(),
                    color: space.color.clone(),
                };
                Some((&space.id, look))
            })),
            agent_identities: Some(by_id(agents, |agent| {
                let identity = ClientAgentIdentity {
                    pane_key: agent.pane_key.clone(),
                    conversation: agent.conversation.clone(),
                    name_is_title: agent.name.as_ref().map(|_| false),
                };
                Some((&agent.pane, identity))
            })),
            ..Default::default()
        };
        let snapshot = ClientShellSnapshot {
            resource_facts: Some(facts),
            view_binding: None,
            popup_command_id: None,
            agent_repositories: agents
                .iter()
                .filter_map(|agent| Some((agent.folder.clone()?, agent.repository.clone()?)))
                .collect(),
            // A row in motion goes by it, so two machines never share one.
            boot_id: if is_id(boot) {
                boot.clone()
            } else {
                format!("remembered:{key}")
            },
            revision: 0,
            config_diagnostic: None,
            product_announcement: None,
            update_available: None,
            update_install_command: String::new(),
            server_keybindings_toml: None,
            latest_release_notes_available: false,
            integration_updates_available: false,
            worktree_directory: String::new(),
            release_notes: None,
            focused_workspace_id: None,
            focused_tab_id: None,
            focused_pane_id: None,
            tab_bar_right: Vec::new(),
            tab_bar_right_separator: String::new(),
            agent_view_label: None,
            agent_order: Vec::new(),
            workspaces: spaces
                .iter()
                .enumerate()
                .map(|(index, space)| space.recall(index + 1))
                .collect(),
            tabs: agents.iter().filter_map(SavedAgent::recall_tab).collect(),
            panes: agents.iter().map(SavedAgent::recall_pane).collect(),
            agents: agents.iter().map(SavedAgent::recall).collect(),
            commands: Vec::new(),
        };
        Remembered {
            snapshot: Box::new(snapshot),
            change_times: changes
                .filter_map(|agent| Some((agent.change, agent.changed_at?.min(seen))))
                .collect(),
        }
    }
}

fn by_id<'a, T: 'a, V>(
    rows: impl IntoIterator<Item = &'a T>,
    entry: impl Fn(&'a T) -> Option<(&'a String, V)>,
) -> BTreeMap<String, V> {
    let entries = rows.into_iter().filter_map(entry);
    entries.map(|(id, value)| (id.clone(), value)).collect()
}

impl SavedSpace {
    /// False when nothing of it can be kept.
    fn clean(&mut self) -> bool {
        self.name = name(&self.name).unwrap_or_default();
        clean_name(&mut self.branch);
        clean_name(&mut self.icon);
        clean_name(&mut self.color);
        self.group.take_if(|group| !is_id(&group.key));
        if let Some(group) = &mut self.group {
            group.name = name(&group.name).unwrap_or_default();
        }
        is_id(&self.id)
    }

    fn recall(&self, number: usize) -> ClientShellWorkspace {
        ClientShellWorkspace {
            workspace_id: self.id.clone(),
            active_tab_id: String::new(),
            new_workspace_cwd: String::new(),
            number,
            label: self.name.clone(),
            custom_label: self.named,
            branch: self.branch.clone(),
            git_ahead_behind: None,
            tokens: Vec::new(),
            worktree: self.group.as_ref().map(|group| ClientShellWorktree {
                key: group.key.clone(),
                label: group.name.clone(),
                is_linked_worktree: group.linked,
            }),
            focused: false,
            agent_status: self.state,
        }
    }
}

impl SavedAgent {
    /// False when nothing of it can be kept.
    fn clean(&mut self) -> bool {
        clean_name(&mut self.name);
        clean_name(&mut self.kind);
        clean_name(&mut self.tab_name);
        clean_name(&mut self.pane_name);
        self.folder.take_if(|folder| !is_id(folder));
        self.repository.take_if(|repository| !is_id(repository));
        self.pane_key.take_if(|key| !is_id(key));
        self.conversation
            .take_if(|talk| !is_id(&talk.agent) || !is_id(&talk.reference));
        is_id(&self.pane)
    }

    fn recall(&self) -> ClientShellAgent {
        ClientShellAgent {
            pane_id: self.pane.clone(),
            workspace_id: self.space.clone(),
            tab_id: self.pane.clone(),
            name: self.name.clone(),
            display_agent: None,
            agent: self.kind.clone(),
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            agent_status: self.state,
            state_change_seq: self.change,
            state_labels: Vec::new(),
            tokens: Vec::new(),
            focused: false,
        }
    }

    /// Its tab, when that has a name. The id is only for this snapshot.
    fn recall_tab(&self) -> Option<ClientShellTab> {
        Some(ClientShellTab {
            tab_id: self.pane.clone(),
            workspace_id: self.space.clone(),
            number: 1,
            label: self.tab_name.clone()?,
            custom_label: true,
            zoomed: false,
            focused: false,
            agent_status: self.state,
        })
    }

    fn recall_pane(&self) -> ClientShellPane {
        ClientShellPane {
            pane_id: self.pane.clone(),
            workspace_id: self.space.clone(),
            tab_id: self.pane.clone(),
            label: self.pane_name.clone(),
            cwd: self.folder.clone(),
            foreground_cwd: None,
            focused: false,
            right_click_passthrough: false,
        }
    }
}
