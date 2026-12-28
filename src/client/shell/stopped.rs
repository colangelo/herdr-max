//! Agents that stopped (`ui.ghosts = "all"`, fork issue 630).
//!
//! No server says that an agent stopped, so the window compares what a machine
//! sends with what it sent before. An agent that was there and is not found again
//! by [`same_agent`] is gone. It stays in the list when it had a name or a pin and
//! ran for a while, and when nobody closed its pane.
//!
//! Who closed a pane is not in what a machine sends. A pane that is gone while its
//! server runs on counts as closed by a person, whoever did it. Only a pane that
//! went with a server that started again leaves its agent in the list.
//!
//! Nothing here starts an agent.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use super::agent_identity::{same_agent, AgentTraits};
use super::change_times::ChangeTimes;
use super::ghosts::{next_change, since_label, HOLD, SEARCH};
use super::remembered::{unix, Members, Remembered, SavedAgent, SavedMachine, SavedStopped};
use super::*;
use crate::api::schema::AgentStatus;
use crate::protocol::ClientPaneProcessState;

/// A shorter run leaves no row: helpers come and go all day. In seconds.
pub(super) const MIN_RUN: u64 = 10 * 60;
/// How long the row stays, in seconds.
pub(super) const KEEP: u64 = 7 * 24 * 60 * 60;

/// What the window knows of the agents of one machine that stopped.
#[derive(Clone, Debug, Default)]
pub(super) struct StoppedAgents {
    /// The machine as it was at the last look. `None` before the first one.
    last: Option<LastLook>,
    gone: Vec<Gone>,
    rows: Option<StoppedRows>,
}

/// Which picture of a machine it was: the connection and the revision.
type Picture = (Option<u64>, u64);

#[derive(Clone, Debug)]
struct LastLook {
    /// `None` for what an earlier window left in the file.
    picture: Option<Picture>,
    members: Members,
    /// Until when the machine was seen, in unix seconds.
    seen: u64,
    /// The machine was away after that, and has not sent anything since.
    gap: bool,
}

/// An agent that is not there any more.
#[derive(Clone, Debug)]
struct Gone {
    saved: SavedStopped,
    /// When it gets a row, unless it is back by then. `None` once it has one.
    due: Option<Instant>,
}

/// The rows as the lists read them.
#[derive(Clone, Debug)]
pub(super) struct StoppedRows {
    pub(super) rows: Remembered,
    /// By the pane id of the row, which is not one of the machine.
    by_row: HashMap<String, StoppedRow>,
    /// When a label changes next, in unix seconds.
    next_change: u64,
}

#[derive(Clone, Debug)]
struct StoppedRow {
    since: u64,
    label: String,
}

impl StoppedRows {
    pub(super) fn since(&self, row: &str) -> u64 {
        self.by_row.get(row).map_or(0, |row| row.since)
    }

    /// `stopped 3m`.
    pub(super) fn label(&self, row: &str) -> Option<&str> {
        self.by_row.get(row).map(|row| row.label.as_str())
    }
}

impl SavedStopped {
    /// The pane id of its row. The pane it had can hold another agent by now, and
    /// two agents can have stopped in one pane.
    fn row(&self) -> String {
        format!("stopped:{}:{}", self.since, self.agent.pane)
    }
}

/// Whether an agent that ran until `ended` stays in the list. Being picked by hand
/// for a superspace will count like a pin.
fn stays(agent: &SavedAgent, ended: u64) -> bool {
    // The first time a window saw it, or its last change when that was before. The
    // agent can be older than both.
    let changed = agent
        .changed_at
        .and_then(|at| u64::try_from(at / 1_000).ok());
    let started = agent.first_seen.into_iter().chain(changed).min();
    let ran = started.map_or(0, |started| ended.saturating_sub(started));
    (agent.name.is_some() || agent.pin.is_some()) && ran >= MIN_RUN
}

/// The place in `agents` of the one that `known` is now.
fn find(machine: &ClientEndpointId, known: &SavedAgent, agents: &[SavedAgent]) -> Option<usize> {
    let traits = |agent| AgentTraits::saved(machine, agent);
    let known_traits = traits(known);
    let in_its_pane = agents.iter().position(|agent| agent.pane == known.pane);
    if in_its_pane.is_some_and(|at| same_agent(&known_traits, &[traits(&agents[at])]).is_some()) {
        return in_its_pane;
    }
    same_agent(
        &known_traits,
        &agents.iter().map(traits).collect::<Vec<_>>(),
    )
}

impl StoppedAgents {
    fn from_file(machine: Option<&SavedMachine>) -> Self {
        let Some(machine) = machine else {
            return Self::default();
        };
        let shown = |saved: &SavedStopped| Gone {
            saved: saved.clone(),
            due: None,
        };
        Self {
            last: Some(LastLook {
                picture: None,
                members: machine.members.clone(),
                seen: machine.last_seen,
                gap: true,
            }),
            gone: machine.stopped.iter().map(shown).collect(),
            rows: None,
        }
    }

    /// The agents that run, with when each was seen first.
    pub(super) fn members(&self) -> Option<&Members> {
        self.last.as_ref().map(|last| &last.members)
    }

    pub(super) fn to_save(&self) -> Vec<SavedStopped> {
        self.gone.iter().map(|gone| gone.saved.clone()).collect()
    }

    /// Compares what the machine sends now with what it sent before. Returns the
    /// panes of the agents that had a row and are back.
    fn look(
        &mut self,
        machine: &ClientEndpointId,
        snapshot: &ClientShellSnapshot,
        changes: &ChangeTimes,
        picture: Picture,
        (now, wall): (Instant, u64),
    ) -> Vec<String> {
        let mut members = Members::of(snapshot, changes);
        let last = self.last.take();
        let restarted = last
            .as_ref()
            .is_some_and(|last| last.members.boot != members.boot);
        // After a gap nobody knows when it was, only until when it was not.
        let ended = last
            .as_ref()
            .filter(|last| last.gap || restarted)
            .map_or(wall, |last| last.seen);
        // Within this time a pane that is gone went with its server.
        let with_server = restarted && wall.saturating_sub(ended) <= SEARCH.as_secs();
        let is_open = |pane: &str| snapshot.panes.iter().any(|open| open.pane_id == pane);

        let mut lost = Vec::new();
        let before = last.map(|last| (last.members.agents, last.members.spaces));
        let (agents, spaces) = before.unwrap_or_default();
        for agent in agents {
            match find(machine, &agent, &members.agents) {
                Some(at) => start_with(&mut members.agents[at], agent.first_seen),
                None => lost.push(agent),
            }
        }
        for agent in &mut members.agents {
            agent.first_seen.get_or_insert(wall);
        }

        let mut back = Vec::new();
        self.gone.retain_mut(|gone| {
            let saved = &mut gone.saved;
            // An agent that ran beside it is another one, whatever its name is.
            let after = |agent: &SavedAgent| {
                agent.pane == saved.agent.pane || agent.first_seen >= Some(saved.since)
            };
            let candidates = members.agents.iter().filter(|agent| after(agent));
            let candidates = candidates.cloned().collect::<Vec<_>>();
            if let Some(at) = find(machine, &saved.agent, &candidates) {
                let pane = &candidates[at].pane;
                let mut agents = members.agents.iter_mut();
                if let Some(agent) = agents.find(|agent| &agent.pane == pane) {
                    start_with(agent, saved.agent.first_seen);
                }
                if gone.due.is_none() {
                    back.push(pane.clone());
                }
                return false;
            }
            if is_open(&saved.agent.pane) {
                saved.pane_gone = false;
            } else if !saved.pane_gone {
                saved.pane_gone = with_server;
                return with_server;
            }
            true
        });

        // The one that starts now has the whole time as well.
        for gone in self.gone.iter_mut().filter(|_| restarted) {
            gone.due = gone.due.map(|_| now + SEARCH);
        }
        for mut agent in lost {
            let pane_gone = !is_open(&agent.pane);
            let space = spaces.iter().find(|space| space.id == agent.space);
            let (Some(space), true) = (space, stays(&agent, ended)) else {
                continue;
            };
            if pane_gone && !with_server {
                continue;
            }
            agent.state = AgentStatus::Unknown;
            agent.waits = false;
            agent.running = None;
            agent.pin = None;
            // An earlier run of the same agent makes room.
            self.gone
                .retain(|gone| find(machine, &gone.saved.agent, &[agent.clone()]).is_none());
            self.gone.push(Gone {
                saved: SavedStopped {
                    since: ended,
                    pane_gone,
                    agent,
                    space: space.clone(),
                },
                due: Some(now + if restarted { SEARCH } else { HOLD }),
            });
        }
        self.last = Some(LastLook {
            picture: Some(picture),
            members,
            seen: wall,
            gap: false,
        });
        back
    }

    /// Gives the ones that are due their row, and drops those that are too old.
    fn pass(&mut self, snapshot: &ClientShellSnapshot, now: Instant) -> bool {
        let processes = snapshot.resource_facts.as_ref();
        let processes = processes.and_then(|facts| facts.pane_process.as_ref());
        let mut changed = false;
        for gone in &mut self.gone {
            if gone.due.is_none_or(|due| now < due) {
                continue;
            }
            let process = processes.and_then(|panes| panes.get(&gone.saved.agent.pane));
            // The server starts this one again by itself.
            if process == Some(&ClientPaneProcessState::Suspended) {
                gone.due = Some(now + HOLD);
                continue;
            }
            gone.due = None;
            changed = true;
        }
        changed
    }

    fn make_rows(&self, key: &str, wall: u64) -> Option<StoppedRows> {
        let shown = self.gone.iter().filter(|gone| gone.due.is_none());
        let shown = shown.map(|gone| &gone.saved).collect::<Vec<_>>();
        if shown.is_empty() {
            return None;
        }
        let mut spaces = Vec::<super::remembered::SavedSpace>::new();
        for stopped in shown.iter().rev() {
            if spaces.iter().all(|space| space.id != stopped.space.id) {
                spaces.push(stopped.space.clone());
            }
        }
        let agent = |stopped: &&SavedStopped| {
            let mut agent = stopped.agent.clone();
            agent.pane = stopped.row();
            agent
        };
        let machine = SavedMachine {
            last_seen: wall,
            members: Members {
                boot: format!("stopped:{key}"),
                by_state: false,
                spaces,
                agents: shown.iter().map(agent).collect(),
            },
            stopped: Vec::new(),
        };
        let age = |stopped: &SavedStopped| Duration::from_secs(wall.saturating_sub(stopped.since));
        let row = |stopped: &&SavedStopped| {
            let row = StoppedRow {
                since: stopped.since,
                label: since_label("stopped", age(stopped)),
            };
            (stopped.row(), row)
        };
        let changes = shown
            .iter()
            .map(|stopped| wall + next_change(age(stopped)).as_secs() - age(stopped).as_secs());
        Some(StoppedRows {
            rows: machine.recall(key),
            by_row: shown.iter().map(row).collect(),
            next_change: changes.min().unwrap_or(u64::MAX),
        })
    }
}

/// Two windows, or the row of the agent, can know an earlier start.
fn start_with(agent: &mut SavedAgent, first_seen: Option<u64>) {
    agent.first_seen = agent.first_seen.into_iter().chain(first_seen).min();
}

impl ClientShellEndpoint {
    pub(super) fn stopped_rows(&self) -> Option<&StoppedRows> {
        self.stopped.as_ref()?.rows.as_ref()
    }

    fn stopped_agent(&self, row: &str) -> Option<&SavedStopped> {
        let gone = &self.stopped.as_ref()?.gone;
        let gone = gone.iter().filter(|gone| gone.due.is_none());
        gone.map(|gone| &gone.saved)
            .find(|saved| saved.row() == row)
    }

    fn tick_stopped(&mut self, now: Instant, wall: u64) -> (bool, Vec<String>) {
        let Some(stopped) = &mut self.stopped else {
            return (false, Vec::new());
        };
        let mut changed = false;
        let mut back = Vec::new();
        let online = self.status == ClientEndpointStatus::Online;
        match (&mut stopped.last, self.snapshot.as_deref()) {
            // What happened there shows when it is back.
            (Some(last), _) if !online => last.gap = true,
            (last, Some(snapshot)) if online => {
                let picture = (self.snapshot_generation, snapshot.revision);
                let looked = last.as_mut().filter(|last| {
                    last.picture == Some(picture) && last.members.boot == snapshot.boot_id
                });
                match looked {
                    // The machine answers again, and this is still the old picture.
                    Some(last) if last.gap => {}
                    Some(last) => {
                        last.seen = wall;
                        changed = stopped.pass(snapshot, now);
                    }
                    None => {
                        let before = stopped.gone.len();
                        let times = &self.change_times;
                        let time = (now, wall);
                        back = stopped.look(&self.endpoint_id, snapshot, times, picture, time);
                        changed = !back.is_empty() || stopped.gone.len() != before;
                    }
                }
            }
            _ => {}
        }
        let before = stopped.gone.len();
        stopped
            .gone
            .retain(|gone| wall.saturating_sub(gone.saved.since) < KEEP);
        changed |= stopped.gone.len() != before;
        let label = stopped
            .rows
            .as_ref()
            .is_some_and(|rows| rows.next_change <= wall);
        let first = stopped.rows.is_none() && stopped.gone.iter().any(|gone| gone.due.is_none());
        if changed || label || first {
            stopped.rows = stopped.make_rows(&self.endpoint_id.storage_key(), wall);
        }
        (changed || label || first, back)
    }
}

impl ClientShellState {
    /// Finds the agents that stopped and those that are back. Returns true when a
    /// row shows something else than before. Does nothing without
    /// `ui.ghosts = "all"`.
    pub(crate) fn tick_stopped(&mut self, now: Instant, wall: SystemTime) -> bool {
        let wall = unix(wall);
        let mut changed = false;
        let mut lit = false;
        for index in 0..self.endpoints.len() {
            let endpoint = &self.endpoints[index];
            if !self.config.ghosts.keeps_stopped()
                || endpoint.status == ClientEndpointStatus::Disabled
            {
                changed |= endpoint.stopped_rows().is_some();
                self.endpoints[index].stopped = None;
                continue;
            }
            if endpoint.stopped.is_none() {
                let known = self.saved_machine(&endpoint.endpoint_id);
                let known = StoppedAgents::from_file(known);
                self.endpoints[index].stopped = Some(Box::new(known));
            }
            let endpoint = &mut self.endpoints[index];
            let (rows, back) = endpoint.tick_stopped(now, wall);
            changed |= rows;
            lit |= !back.is_empty();
            back.into_iter().for_each(|pane| endpoint.light(pane));
            if rows {
                endpoint.refresh_members(&self.config.superspaces);
            }
        }
        if lit {
            self.refresh_ghosts(now);
        }
        changed
    }

    pub(super) fn is_stopped_agent(&self, endpoint_id: &ClientEndpointId, row: &str) -> bool {
        self.stopped_agent(endpoint_id, row).is_some()
    }

    fn stopped_agent(&self, endpoint_id: &ClientEndpointId, row: &str) -> Option<&SavedStopped> {
        let mut endpoints = self.endpoints.iter();
        let endpoint = endpoints.find(|endpoint| &endpoint.endpoint_id == endpoint_id)?;
        endpoint.stopped_agent(row)
    }

    /// The row of an agent that stopped under the pointer.
    pub(super) fn stopped_agent_at(&self, point: (u16, u16)) -> Option<(ClientEndpointId, String)> {
        let mut rows = self.hits.endpoint_agents.iter();
        let (_, endpoint_id, row) = rows.find(|(rect, _, _)| super::contains(*rect, point))?;
        self.is_stopped_agent(endpoint_id, row)
            .then(|| (endpoint_id.clone(), row.clone()))
    }

    /// Goes to the pane an agent stopped in, or says that there is none. It never
    /// starts anything: no window can ask a server to resume a conversation.
    /// Returns whether it went.
    pub(super) fn open_stopped_agent(
        &mut self,
        endpoint_id: &ClientEndpointId,
        row: &str,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(stopped) = self.stopped_agent(endpoint_id, row) else {
            return false;
        };
        outcome.repaint = true;
        if !stopped.pane_gone {
            let pane = ClientEndpointFocusTarget::Pane(stopped.agent.pane.clone());
            return self.focus_or_activate(endpoint_id.clone(), pane, outcome);
        }
        let agent = &stopped.agent;
        let kind = agent.kind.as_deref();
        let name = agent.name.as_deref().or(kind).unwrap_or("The agent");
        let title = format!("{name} stopped, and its pane is gone");
        let body = match &agent.conversation {
            Some(talk) => {
                let folder = agent.folder.as_deref();
                let folder = folder.map_or(String::new(), |folder| format!(", in {folder}"));
                format!(
                    "Its {} conversation is {}{folder}. Herdr cannot resume it.",
                    talk.agent, talk.reference
                )
            }
            None => "Its conversation is not known.".to_owned(),
        };
        // An id is kept as the machine sent it.
        let (body, _) = crate::tasks::clean(&body, 400);
        let code = format!("stopped-agent:{row}");
        // It answers a click, so it says it every time.
        self.endpoint_notice_seen.retain(|key| key.code != code);
        self.push_endpoint_notice(ClientEndpointNoticeKind::Unavailable, code, title, body);
        false
    }

    /// Takes the row of an agent that stopped out of the list.
    pub(super) fn remove_stopped_agent(&mut self, endpoint_id: &ClientEndpointId, row: &str) {
        let mut endpoints = self.endpoints.iter_mut();
        let endpoint = endpoints.find(|endpoint| &endpoint.endpoint_id == endpoint_id);
        if let Some(stopped) = endpoint.and_then(|endpoint| endpoint.stopped.as_mut()) {
            stopped.gone.retain(|gone| gone.saved.row() != row);
            // The next tick makes them again.
            stopped.rows = None;
        }
    }

    pub(super) fn open_stopped_context_menu(
        &mut self,
        endpoint_id: ClientEndpointId,
        row: String,
        x: u16,
        y: u16,
    ) {
        let Some(stopped) = self.stopped_agent(&endpoint_id, &row) else {
            return;
        };
        let has_pane = !stopped.pane_gone;
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Stopped {
                endpoint_id,
                row,
                has_pane,
            },
            x,
            y,
            highlighted: 0,
        }));
    }
}
