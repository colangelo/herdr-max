//! Which repository an agent works for when its folder is a worktree somewhere else.
//! Only the machine of the agent can tell, and a window needs it to keep the agent in a
//! group of folders (fork issue 715). Git's files are read by the worker that refreshes
//! the Git status, never on the main loop.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use super::App;
use crate::protocol::ClientShellSnapshot;

/// Folders, and the repository of those that are a linked worktree.
pub(crate) type FoundRepositories = BTreeMap<String, Option<String>>;

#[derive(Debug, Default)]
pub(crate) struct AgentRepositories {
    /// Where agents work, as the last snapshot said.
    folders: BTreeSet<String>,
    found: FoundRepositories,
    /// One of the folders was never looked at.
    unread: bool,
}

impl AgentRepositories {
    /// The repository of `folder` when that is a linked worktree of it.
    pub(crate) fn of(&self, folder: &str) -> Option<&str> {
        self.found.get(folder)?.as_deref()
    }

    /// The worker has to run, also when no window shows a space of this machine: a
    /// window on another machine lists its agents all the same.
    pub(crate) fn unread(&self) -> bool {
        self.unread
    }

    /// Notes where agents work. True when one of the folders was never looked at.
    fn note(&mut self, snapshot: &ClientShellSnapshot) -> bool {
        let agents = snapshot.agents.iter().map(|agent| agent.pane_id.as_str());
        let agents = agents.collect::<BTreeSet<_>>();
        let panes = snapshot.panes.iter();
        let folders = panes
            .filter(|pane| agents.contains(pane.pane_id.as_str()))
            .filter_map(|pane| pane.cwd.as_deref())
            .collect::<BTreeSet<_>>();
        if folders.iter().copied().eq(self.folders.iter()) {
            return false;
        }
        self.folders = folders.into_iter().map(str::to_owned).collect();
        self.unread = !self.to_read(false).is_empty();
        self.unread
    }

    /// The folders to look at: all of them, or those never looked at.
    pub(super) fn to_read(&self, all: bool) -> Vec<String> {
        let folders = self.folders.iter();
        let folders = folders.filter(|folder| all || !self.found.contains_key(*folder));
        folders.cloned().collect()
    }

    /// True when a window has to hear of it.
    fn take(&mut self, found: FoundRepositories) -> bool {
        let before = self.found.clone();
        self.found.extend(found);
        self.found.retain(|folder, _| self.folders.contains(folder));
        self.unread = !self.to_read(false).is_empty();
        let linked = |found: &FoundRepositories| {
            let found = found.iter().filter(|(_, repository)| repository.is_some());
            found
                .map(|(folder, repository)| (folder.clone(), repository.clone()))
                .collect::<Vec<_>>()
        };
        linked(&before) != linked(&self.found)
    }
}

/// Looks at each folder on the disk.
pub(super) fn read(folders: Vec<String>) -> FoundRepositories {
    let found = folders.into_iter().map(|folder| {
        let space = crate::workspace::git_space_metadata(Path::new(&folder));
        let repository = space.filter(|space| space.is_linked_worktree);
        (folder, repository.map(|space| space.key))
    });
    found.collect()
}

impl App {
    /// Notes where the agents of `snapshot` work and has new folders looked at.
    pub(crate) fn note_agent_folders(&mut self, snapshot: &ClientShellSnapshot) {
        // A view's folders are on the far machine: no Git is read for them.
        #[cfg(unix)]
        if self.view.is_some() {
            return;
        }
        if self.agent_repositories.note(snapshot) {
            self.request_git_identity_refresh(Instant::now());
        }
    }

    pub(super) fn take_agent_repositories(&mut self, found: FoundRepositories) -> bool {
        let changed = self.agent_repositories.take(found);
        if changed {
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

    /// A server with one agent in each of `folders`.
    fn server(folders: &[&Path]) -> App {
        let mut config = crate::config::Config::default();
        config.ui.sidebar.spaces.rows = vec![vec![crate::config::SpaceSidebarToken::Workspace]];
        let mut app = App::new(
            &config,
            crate::app::AppPolicy::TEST,
            None,
            tokio::sync::mpsc::unbounded_channel().1,
            crate::api::EventHub::default(),
        );
        for folder in folders {
            let space = Workspace::test_new("agent");
            let terminal = space.tabs[0].panes.values().next().expect("pane");
            let terminal = terminal.attached_terminal_id.clone();
            app.state.workspaces.push(space);
            app.state.ensure_test_terminals();
            let terminal = app.state.terminals.get_mut(&terminal).expect("terminal");
            terminal.cwd = folder.to_path_buf();
            terminal.set_detected_state(
                Some(crate::detect::Agent::Claude),
                crate::detect::AgentState::Idle,
            );
        }
        app.state.active = Some(0);
        app
    }

    fn sent(app: &App) -> ClientShellSnapshot {
        crate::server::client_shell::snapshot(app, "boot", 1, None, None)
    }

    async fn answer(app: &mut App) {
        app.start_git_status_refresh_if_due(Instant::now());
        let done = async {
            while app.git_refresh_in_flight {
                let event = app.event_rx.recv().await.expect("the worker answers");
                app.handle_internal_event_with_render_impact(event);
            }
        };
        let limit = std::time::Duration::from_secs(5);
        tokio::time::timeout(limit, done).await.expect("in time");
    }

    #[tokio::test]
    async fn a_window_hears_the_repository_of_an_agent_in_a_worktree() {
        let (base, repository, worktree) =
            crate::workspace::test_support::create_repo_with_linked_worktree("agent-repo");
        let inside = worktree.join("src");
        std::fs::create_dir_all(&inside).unwrap();
        let mut app = server(&[&repository, &worktree, &inside, &base]);
        // No Git status is shown, so nothing would read Git by itself.
        assert!(app.git_refresh_deadline().is_none());
        let first = sent(&app);
        assert_eq!(first.agents.len(), 4);
        assert!(first.agent_repositories.is_empty());

        app.note_agent_folders(&first);
        answer(&mut app).await;
        let key = std::fs::canonicalize(repository.join(".git")).unwrap();
        let key = key.display().to_string();
        let expected =
            [&worktree, &inside].map(|folder| (folder.display().to_string(), key.clone()));
        let second = sent(&app);
        assert_eq!(second.agent_repositories, BTreeMap::from(expected));

        // The same folders are not looked at again for each frame.
        app.note_agent_folders(&second);
        assert!(app.git_refresh_deadline().is_none());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_folder_that_no_agent_works_in_is_forgotten() {
        let app = server(&[Path::new("/srv/one")]);
        let mut known = AgentRepositories::default();
        let here = sent(&app);
        assert!(known.note(&here));
        let linked = |folder: &str| (folder.to_owned(), Some("/srv/shop/.git".to_owned()));
        assert!(known.take(BTreeMap::from([linked("/srv/one")])));
        assert!(!known.take(BTreeMap::from([linked("/srv/one")])));
        assert_eq!(known.of("/srv/one"), Some("/srv/shop/.git"));

        assert!(known.note(&sent(&server(&[Path::new("/srv/two")]))));
        assert_eq!(known.to_read(false), ["/srv/two"]);
        assert!(known.take(BTreeMap::from([("/srv/two".to_owned(), None)])));
        assert_eq!(known.of("/srv/one"), None);
        assert_eq!(known.to_read(false), Vec::<String>::new());
        assert_eq!(known.to_read(true), ["/srv/two"]);
    }
}
