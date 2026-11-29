//! A suspended pane across a restart and a live handoff (fork issue 369,
//! core-phase3 D2: a program is never started twice).
//!
//! Protected behaviour, which these tests pin before the fix changes the
//! restore:
//! - P1: a suspended core pane saves its core link, and a restore checks
//!   that link before it starts anything: while the program may run where
//!   core does not answer, the pane waits and nothing starts.
//! - P2: a suspended pane keeps its place, folder, label, launch command and
//!   resume plan in the save.
//! - P3: once its old program is gone, a restored suspended pane starts as
//!   any restored pane does: its agent by its resume plan, else a shell.

use super::*;
use crate::app::AppState;
use crate::platform::{ProgramIdentity, SuspendCause};
use crate::terminal::state::Suspension;

const RESUME_ARGV: [&str; 3] = ["herdr-suspend-369", "--resume", "sid-369"];

/// This test process: a program that runs.
fn own_program() -> Option<ProgramIdentity> {
    ProgramIdentity::of(std::process::id(), crate::platform::process_start)
}

/// This process's pid with another start token: a program the process table
/// proves gone (its pid was reused).
fn gone_program() -> Option<ProgramIdentity> {
    own_program().map(|program| ProgramIdentity {
        started: program.started.wrapping_add(1),
        ..program
    })
}

/// A session with one pane, labelled and with a launch command, suspended
/// by `suspension`; its agent is resumable when `agent`.
fn suspended_session(suspension: Suspension, agent: bool) -> AppState {
    let mut state = AppState::test_new();
    state.workspaces = vec![crate::workspace::Workspace::test_new("suspended")];
    state.active = Some(0);
    state.ensure_test_terminals();
    let pane_id = state.workspaces[0].tabs[0].root_pane;
    let terminal_id = state.workspaces[0].terminal_id(pane_id).cloned().unwrap();
    let terminal = state.terminals.get_mut(&terminal_id).unwrap();
    terminal.set_manual_label("kept".into());
    terminal.launch_argv = Some(vec!["/bin/sh".into()]);
    if agent {
        terminal.restore_reported_resume(crate::agent_resume::ReportedAgentResume {
            source: "herdr-test".into(),
            agent: "claude".into(),
            argv: RESUME_ARGV.iter().map(|arg| arg.to_string()).collect(),
        });
    }
    assert!(state.suspend_pane(pane_id, std::time::Instant::now(), suspension));
    state.assert_invariants_for_test();
    state
}

fn suspension(
    cause: SuspendCause,
    program: Option<ProgramIdentity>,
    agent: Option<ProgramIdentity>,
) -> Suspension {
    let mut suspension = Suspension::new(cause);
    suspension.program = program;
    suspension.agent = agent;
    suspension
}

fn capture(state: &AppState) -> SessionSnapshot {
    crate::persist::capture(
        &state.workspaces,
        &state.terminals,
        &crate::terminal::TerminalRuntimeRegistry::new(),
        Some(0),
        0,
        None,
    )
}

/// The saved session as the next server reads it.
fn through_json(snapshot: &SessionSnapshot) -> SessionSnapshot {
    serde_json::from_str(&serde_json::to_string(snapshot).unwrap()).unwrap()
}

/// What a restore built, as the next server's state.
struct Restored {
    state: AppState,
    runtimes: crate::terminal::TerminalRuntimeRegistry,
}

impl Restored {
    fn new(session: RestoredSession) -> Self {
        let (workspaces, terminals, runtimes) = session;
        let mut state = AppState::test_new();
        state.workspaces = workspaces;
        state.terminals = terminals;
        state.active = Some(0);
        state.assert_invariants_for_test();
        Self {
            state,
            runtimes: runtimes.into(),
        }
    }

    fn terminal(&self) -> &TerminalState {
        let pane_id = self.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = self.state.workspaces[0].terminal_id(pane_id).unwrap();
        &self.state.terminals[terminal_id]
    }

    fn started(&self) -> bool {
        self.runtimes.get(&self.terminal().id).is_some()
    }

    fn shutdown(mut self) {
        for (_, runtime) in self.runtimes.drain() {
            runtime.shutdown();
        }
    }
}

/// A restart: the next server restores the saved session.
fn restart(snapshot: &SessionSnapshot, resume_agents: bool) -> Restored {
    let (events, _rx) = mpsc::channel(64);
    Restored::new(super::restore(
        &through_json(snapshot),
        None,
        24,
        80,
        0,
        "/bin/sh",
        crate::config::ShellModeConfig::NonLogin,
        resume_agents,
        events,
        Arc::new(Notify::new()),
        Arc::new(RenderSignal::new()),
    ))
}

/// A live handoff: the importing server restores the old server's snapshot
/// with the runtimes it handed over, none for a suspended pane.
fn live_handoff(snapshot: &SessionSnapshot) -> Restored {
    let (events, _rx) = mpsc::channel(64);
    Restored::new(
        super::restore_handoff(
            &through_json(snapshot),
            0,
            "/bin/sh",
            crate::config::ShellModeConfig::NonLogin,
            &mut HashMap::new(),
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        )
        .expect("the handoff restores"),
    )
}

// P1: a suspended core pane saves its link; with core not answering and its
// program running, the restore holds the link and starts nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_suspended_core_pane_saves_its_link_and_waits_while_its_program_may_run() {
    std::env::set_var(
        "HC_SOCKET",
        format!("/tmp/hcp-369-none-{}.sock", std::process::id()),
    );
    let link = crate::pane::CoreTerminalLink {
        session: crate::pane::core_session_name(),
        address: "t7".into(),
        program: own_program(),
        agent: None,
        launch: None,
        far_pid: None,
        machine_cwd: None,
    };
    let mut held = suspension(SuspendCause::HolderLost, own_program(), None);
    held.core_link = Some(link.clone());
    let snapshot = capture(&suspended_session(held, true));
    let pane = &snapshot.workspaces[0].tabs[0].panes.values().next().unwrap();
    assert_eq!(
        pane.core_terminal.as_ref().map(|saved| saved.link()),
        Some(link.clone()),
        "the link is saved"
    );

    for restored in [restart(&snapshot, true), live_handoff(&snapshot)] {
        assert!(!restored.started(), "nothing started");
        assert_eq!(
            restored.terminal().core_waiting().map(|waiting| &waiting.link),
            Some(&link),
            "the pane holds its link"
        );
        restored.shutdown();
    }
}

// P2 and P3: a suspended agent pane whose old program is gone keeps its
// place, folder, label, launch command and resume plan, and the restore
// resumes its agent by that plan, as for any restored agent pane.
#[tokio::test]
async fn a_suspended_agent_pane_whose_program_is_gone_restores_by_its_plan() {
    let state = suspended_session(
        suspension(SuspendCause::PaneJobEnded, gone_program(), None),
        true,
    );
    let snapshot = capture(&state);
    let pane = snapshot.workspaces[0].tabs[0].panes.values().next().unwrap();
    assert_eq!(pane.cwd, state.workspaces[0].identity_cwd);
    assert_eq!(pane.label.as_deref(), Some("kept"));
    assert_eq!(pane.launch_argv, Some(vec!["/bin/sh".to_string()]));
    assert_eq!(
        pane.agent_resume.as_ref().map(|resume| resume.argv.clone()),
        Some(RESUME_ARGV.iter().map(|arg| arg.to_string()).collect())
    );
    assert_eq!(pane.core_terminal, None);

    let restored = restart(&snapshot, true);
    let terminal = restored.terminal();
    assert!(!terminal.is_suspended());
    assert_eq!(terminal.manual_label.as_deref(), Some("kept"));
    assert_eq!(
        terminal
            .pending_agent_resume_plan
            .as_ref()
            .map(|plan| plan.argv.clone()),
        Some(RESUME_ARGV.iter().map(|arg| arg.to_string()).collect()),
        "its agent resumes by its plan"
    );
    restored.shutdown();
}

// P3: a suspended shell pane whose old program is gone starts a fresh shell
// at once, on a restart and on a live handoff.
#[tokio::test]
async fn a_suspended_shell_pane_whose_program_is_gone_restores_as_a_shell() {
    let snapshot = capture(&suspended_session(
        suspension(SuspendCause::TerminalGone, gone_program(), gone_program()),
        false,
    ));
    for restored in [restart(&snapshot, false), live_handoff(&snapshot)] {
        assert!(restored.started(), "a fresh shell");
        assert!(!restored.terminal().is_suspended());
        restored.shutdown();
    }
}
