//! What a window knows about the other machines from before it started (fork
//! issue 630, `ui.ghosts`).
//!
//! While a machine answers, its spaces and agents are kept in a [`file`]. A
//! window that starts while that machine does not answer shows them as away. Under
//! `"all"` the file has this machine too, and the agents that [stopped].
//!
//! [stopped]: super::stopped
//!
//! What comes from the file is never in [`ClientShellEndpoint::snapshot`], so
//! nothing can take it for a machine that answers. Only the code that lists rows
//! reads it, through [`ClientShellEndpoint::listed_snapshot`].

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use file::{Found, Machines};
pub(super) use file::{Members, SavedAgent, SavedMachine, SavedSpace, SavedStopped};

use super::change_times::ChangeTimes;
use super::*;

mod file;

/// The file is written at most once in this time, and once more when the window
/// closes.
const WRITE_EVERY: Duration = Duration::from_secs(30);

/// The last known members of a machine that has not answered since the window
/// started.
#[derive(Clone, Debug)]
pub(super) struct Remembered {
    pub(super) snapshot: Box<ClientShellSnapshot>,
    pub(super) change_times: ChangeTimes,
}

#[derive(Default)]
pub(super) enum MemberFile {
    #[default]
    Unread,
    Read {
        /// What the file holds, as far as this window knows.
        machines: Machines,
        next_write: Instant,
    },
    /// A later herdr wrote the file. This window leaves it alone.
    Newer,
}

impl ClientShellEndpoint {
    /// What the lists show of this machine: what it sent, or as long as it has not
    /// answered what this window remembers. Only for rows. Nobody may take it for
    /// the state of the machine.
    pub(super) fn listed_snapshot(&self) -> Option<&ClientShellSnapshot> {
        let remembered = || Some(&*self.shown_memory()?.snapshot);
        self.snapshot.as_deref().or_else(remembered)
    }

    /// When the agents of [`listed_snapshot`](Self::listed_snapshot) changed.
    pub(super) fn listed_change_times(&self) -> &ChangeTimes {
        let remembered = self.shown_memory();
        remembered.map_or(&self.change_times, |remembered| &remembered.change_times)
    }

    fn shown_memory(&self) -> Option<&Remembered> {
        self.remembered
            .as_ref()
            .filter(|_| self.presence().is_away())
    }

    /// Whether the file has this machine. This computer is in it for the agents that
    /// stopped here.
    fn is_kept(&self) -> bool {
        (!self.endpoint_id.is_local() || self.stopped.is_some())
            && self.status != ClientEndpointStatus::Disabled
    }

    /// What the file holds of this machine at `wall`. `known` is what this window
    /// wrote or read last. `None` when nothing is known.
    fn to_save(&self, known: Option<&SavedMachine>, wall: SystemTime) -> Option<SavedMachine> {
        let stopped = self.stopped.as_deref();
        let machine = match self.snapshot.as_deref() {
            Some(snapshot) => SavedMachine {
                last_seen: self.link.last_seen().unwrap_or_else(|| unix(wall)),
                members: stopped
                    .and_then(|stopped| stopped.members().cloned())
                    .unwrap_or_else(|| Members::of(snapshot, &self.change_times)),
                stopped: Vec::new(),
            },
            None => known?.clone(),
        };
        Some(SavedMachine {
            stopped: stopped.map(|stopped| stopped.to_save()).unwrap_or_default(),
            ..machine
        })
    }
}

impl ClientShellState {
    /// Reads the file once, gives machines that have not answered their rows back,
    /// and writes what changed when it is time. The rows show later, by
    /// [`tick_ghosts`](Self::tick_ghosts).
    pub(crate) fn tick_remembered(&mut self, now: Instant, wall: SystemTime) {
        if !self.config.ghosts.on() {
            self.member_file = MemberFile::Unread;
            return;
        }
        if matches!(self.member_file, MemberFile::Unread) {
            let Some(path) = self.member_path() else {
                return;
            };
            self.member_file = match file::load(&path) {
                Found::Newer => MemberFile::Newer,
                Found::Machines(machines) => MemberFile::Read {
                    machines,
                    next_write: now + WRITE_EVERY,
                },
            };
        }
        let MemberFile::Read {
            machines,
            next_write,
        } = &mut self.member_file
        else {
            return;
        };
        let mut recalled = false;
        for endpoint in &mut self.endpoints {
            endpoint.link.note_last_seen(now, wall);
            let silent = endpoint.snapshot.is_none() && endpoint.remembered.is_none();
            if !silent
                || endpoint.endpoint_id.is_local()
                || matches!(
                    endpoint.status,
                    ClientEndpointStatus::Online | ClientEndpointStatus::Disabled
                )
            {
                continue;
            }
            let key = endpoint.endpoint_id.storage_key();
            if let Some(machine) = machines.get(&key) {
                let seen = UNIX_EPOCH.checked_add(Duration::from_secs(machine.last_seen));
                let age = seen.and_then(|seen| wall.duration_since(seen).ok());
                endpoint.remembered = Some(machine.recall(&key));
                endpoint.link.recall(now, age.unwrap_or_default());
                recalled = true;
            }
        }
        let due = *next_write <= now;
        if due {
            *next_write = now + WRITE_EVERY;
        }
        if recalled {
            self.refresh_superspaces();
            self.refresh_ghosts(now);
        }
        if due {
            self.store_members(wall, false);
        }
    }

    /// What the file holds of a machine, as far as this window knows.
    pub(super) fn saved_machine(&self, id: &ClientEndpointId) -> Option<&SavedMachine> {
        match &self.member_file {
            MemberFile::Read { machines, .. } => machines.get(&id.storage_key()),
            MemberFile::Unread | MemberFile::Newer => None,
        }
    }

    /// `None` in a window that has no use for the file: without other machines, and
    /// without agents that stopped.
    fn member_path(&self) -> Option<PathBuf> {
        let mut endpoints = self.endpoints.iter();
        let several = self.config.ghosts.keeps_stopped()
            || endpoints.any(|endpoint| !endpoint.endpoint_id.is_local());
        let preferences = self.config.preferences_path.as_deref();
        preferences.filter(|_| several).map(file::path_beside)
    }

    /// Writes what this window knows when it closes, with the time of now for a
    /// machine that is online.
    pub(crate) fn close_member_file(&mut self) {
        self.store_members(SystemTime::now(), true);
    }

    /// Writes what this window has seen since it wrote last. A machine that is
    /// online is no news by itself; `closing` keeps when it was seen last too.
    fn store_members(&mut self, wall: SystemTime, closing: bool) {
        let path = self.member_path();
        let (Some(path), MemberFile::Read { machines, .. }) = (path, &mut self.member_file) else {
            return;
        };
        let kept = self.endpoints.iter().filter(|endpoint| endpoint.is_kept());
        let kept = kept
            .map(|endpoint| (endpoint.endpoint_id.storage_key(), endpoint))
            .collect::<Vec<_>>();
        let mut news = Machines::new();
        for (key, endpoint) in &kept {
            let known = machines.get(key);
            let Some(own) = endpoint.to_save(known, wall) else {
                continue;
            };
            let online = endpoint.status == ClientEndpointStatus::Online;
            if known.is_none_or(|known| {
                known.members != own.members
                    || known.stopped != own.stopped
                    || (known.last_seen != own.last_seen && (closing || !online))
            }) {
                news.insert(key.clone(), own);
            }
        }
        let keys = kept.iter().map(|(key, _)| key).collect::<HashSet<_>>();
        if news.is_empty() && machines.keys().all(|key| keys.contains(key)) {
            return;
        }
        // Another window on the same server writes the same file.
        let mut next = match file::load(&path) {
            Found::Machines(machines) => machines,
            Found::Newer => {
                self.member_file = MemberFile::Newer;
                return;
            }
        };
        next.retain(|key, _| keys.contains(key));
        for (key, own) in news {
            // This window compares with what it saw itself, or two windows that see
            // one agent differently would write for ever.
            machines.insert(key.clone(), own.clone());
            if next
                .get(&key)
                .is_none_or(|other| other.last_seen <= own.last_seen)
            {
                next.insert(key, own);
            }
        }
        machines.retain(|key, _| keys.contains(key));
        if let Err(error) = file::store(&path, &next) {
            tracing::warn!(%error, "failed to store the last known agents");
        }
    }
}

pub(super) fn unix(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
