//! What opens in "the folder of this pane" opens where the pane is now (#671).
//! What a pane knows of its folder can be seconds old; that is good enough for
//! a label and for nothing else.

use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};

use super::App;
use crate::api::schema::{
    Method, PaneMoveDestination, PaneMoveParams, PaneSplitParams, Request, SplitDirection,
    TabCreateParams, WorkspaceCreateParams,
};

/// An app with one pane whose program went from `old` to `now` unseen.
struct Moved {
    app: App,
    program: std::process::Child,
    root: PathBuf,
    old: PathBuf,
    now: PathBuf,
}

impl Moved {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "herdr-opening-cwd-{name}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        for dir in ["old", "now"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let root = root.canonicalize().unwrap();
        let (old, now) = (root.join("old"), root.join("now"));
        let mut program = std::process::Command::new("/bin/sleep");
        program.arg("60").current_dir(&now);
        // A session of its own: closing a pane hangs up the whole session of
        // its program, which would be the one of the test runner.
        unsafe {
            program.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        let program = program.spawn().unwrap();

        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("one")];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 40);
        app.state.ensure_test_terminals();
        let root_pane = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0]
            .terminal_id(root_pane)
            .unwrap()
            .clone();
        let (runtime, _) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        app.terminal_runtimes.insert(terminal_id, runtime);
        let moved = Self {
            app,
            program,
            root,
            old,
            now,
        };
        moved.forget();
        moved
    }

    fn pane(&self) -> crate::layout::PaneId {
        self.app.state.workspaces[0].tabs[0].root_pane
    }

    /// Back to what the pane saw last.
    fn forget(&self) {
        let workspace = &self.app.state.workspaces[0];
        let terminal = workspace.terminal_id(self.pane()).unwrap();
        let runtime = self.app.terminal_runtimes.get(terminal).unwrap();
        runtime.test_last_seen_in(self.program.id(), self.old.clone());
    }

    /// The folder of the terminal that `open` opens.
    fn opened(&mut self, open: impl FnOnce(&mut App)) -> PathBuf {
        self.forget();
        let before: Vec<_> = self.app.state.terminals.keys().cloned().collect();
        open(&mut self.app);
        let terminals = self.app.state.terminals.iter();
        let mut new = terminals.filter(|(id, _)| !before.contains(id));
        let (_, terminal) = new.next().expect("something opened");
        assert!(new.next().is_none(), "one terminal at a time");
        terminal.cwd.clone()
    }
}

impl Drop for Moved {
    fn drop(&mut self) {
        for (_, runtime) in self.app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
        let _ = self.program.kill();
        let _ = self.program.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn call(app: &mut App, method: Method) {
    let response = app.handle_api_request(Request {
        id: "open".into(),
        method,
    });
    assert!(!response.contains("\"error\""), "{response}");
}

fn split(app: &mut App) {
    call(
        app,
        Method::PaneSplit(PaneSplitParams {
            workspace_id: None,
            target_pane_id: None,
            direction: SplitDirection::Right,
            ratio: None,
            cwd: None,
            focus: false,
            right_click: Default::default(),
            env: Default::default(),
            on: None,
        }),
    );
}

#[tokio::test]
async fn panes_tabs_and_workspaces_open_where_the_pane_is_now() {
    let mut moved = Moved::new("api");
    let now = moved.now.clone();
    assert_eq!(moved.opened(split), now, "a split");
    let tab = Method::TabCreate(TabCreateParams {
        workspace_id: None,
        cwd: None,
        focus: false,
        label: None,
        env: Default::default(),
        on: None,
    });
    assert_eq!(moved.opened(|app| call(app, tab)), now, "a tab");

    let source = moved.app.public_workspace_id(0);
    let workspace = Method::WorkspaceCreate(WorkspaceCreateParams {
        source_workspace_id: Some(source),
        cwd: None,
        focus: false,
        label: None,
        env: Default::default(),
        on: None,
    });
    assert_eq!(moved.opened(|app| call(app, workspace)), now, "a workspace");
}

#[tokio::test]
async fn popups_and_commands_open_where_the_pane_is_now() {
    let mut moved = Moved::new("commands");
    let now = moved.now.clone();
    let sleep = ["/bin/sleep".to_string(), "60".to_string()];

    let (env, cwd) = moved.app.custom_command_env();
    assert_eq!(cwd.as_ref(), Some(&now));
    let named = env.iter().find(|(key, _)| key == "HERDR_ACTIVE_PANE_CWD");
    assert_eq!(named.map(|(_, cwd)| Path::new(cwd)), Some(now.as_path()));

    let popup = moved.opened(|app| {
        app.spawn_popup_argv_command(&sleep, None, Vec::new(), Default::default())
            .unwrap();
    });
    assert_eq!(popup, now, "a popup");
    moved.app.close_popup_pane();

    let pane = crate::config::CustomCommandKeybind {
        bindings: Default::default(),
        label: "pane".into(),
        command: "/bin/sleep 60".into(),
        action: crate::config::CustomCommandAction::Pane,
        description: None,
        width: None,
        height: None,
        spare: false,
    };
    let pane = moved.opened(|app| app.execute_custom_command_binding(&pane, None).unwrap());
    assert_eq!(pane, now, "a command in a pane");
    let source = moved.pane();
    let tab = &mut moved.app.state.workspaces[0].tabs[0];
    tab.layout.focus_pane(source);

    moved.forget();
    let (_, overlay) = moved
        .app
        .spawn_overlay_argv_command(&sleep, None, Vec::new(), Vec::new())
        .unwrap();
    overlay.runtime.shutdown();
    assert_eq!(overlay.terminal.cwd, now, "a command over a pane");
}

#[tokio::test]
async fn a_respawn_and_a_moved_pane_keep_the_folder_of_now() {
    let mut moved = Moved::new("respawn");
    let pane = moved.pane();
    let (_, respawn) = moved
        .app
        .prepare_respawn(pane, super::api::RespawnTarget::Shell)
        .expect("a respawn");
    assert_eq!(respawn.finish.cwd, moved.now);

    // A pane that moves out names its new workspace after its folder.
    split(&mut moved.app);
    moved.forget();
    let pane_id = moved.app.public_pane_id(0, pane).unwrap();
    call(
        &mut moved.app,
        Method::PaneMove(PaneMoveParams {
            pane_id,
            destination: PaneMoveDestination::NewWorkspace {
                label: None,
                tab_label: None,
            },
            focus: false,
        }),
    );
    assert_eq!(moved.app.state.workspaces[1].identity_cwd, moved.now);
}

// A worktree, a plugin and a saved icon ask for the folder of the workspace.
#[tokio::test]
async fn a_workspace_asks_its_first_pane_where_it_is_now() {
    let moved = Moved::new("workspace");
    let (terminals, runtimes) = (&moved.app.state.terminals, &moved.app.terminal_runtimes);
    let workspace = &moved.app.state.workspaces[0];
    let shown = workspace.resolved_identity_cwd_from(terminals, runtimes);
    assert_eq!(shown.as_ref(), Some(&moved.old));
    let opened = workspace.opening_cwd_from(terminals, runtimes);
    assert_eq!(opened.as_ref(), Some(&moved.now));
}

// Every redraw asks this for every workspace: it must not walk.
#[tokio::test]
async fn a_redraw_reads_what_the_pane_knows() {
    let moved = Moved::new("redraw");
    let shown = moved.app.resolved_new_workspace_cwd_from_tab(0, Some(0));
    assert_eq!(shown, moved.old);
}
