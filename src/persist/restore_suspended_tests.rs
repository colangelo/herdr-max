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
            true,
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
    let pane = &snapshot.workspaces[0].tabs[0]
        .panes
        .values()
        .next()
        .unwrap();
    assert_eq!(
        pane.core_terminal.as_ref().map(|saved| saved.link()),
        Some(link.clone()),
        "the link is saved"
    );

    for restored in [restart(&snapshot, true), live_handoff(&snapshot)] {
        assert!(!restored.started(), "nothing started");
        assert_eq!(
            restored
                .terminal()
                .core_waiting()
                .map(|waiting| &waiting.link),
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
    let pane = snapshot.workspaces[0].tabs[0]
        .panes
        .values()
        .next()
        .unwrap();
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

// Fork issue 369: a suspended pane saves its cause and the programs its
// resume waits for; a core pane's link carries them instead; files without
// the record, or with parts of it, still load.
#[test]
fn a_suspended_pane_saves_its_cause_and_programs_and_older_files_still_load() {
    let program = ProgramIdentity {
        pid: 4100,
        started: 1,
    };
    let agent = ProgramIdentity {
        pid: 4101,
        started: 2,
    };
    let saved = suspension(SuspendCause::TerminalGone, Some(program), Some(agent));
    let json = serde_json::to_string(&capture(&suspended_session(saved.clone(), true))).unwrap();
    assert!(
        json.contains(
            r#""suspension":{"cause":"terminal_gone","pid":4100,"pid_started":1,"agent_pid":4101,"agent_pid_started":2}"#
        ),
        "{json}"
    );
    let snapshot: SessionSnapshot = serde_json::from_str(&json).unwrap();
    let pane = snapshot.workspaces[0].tabs[0]
        .panes
        .values()
        .next()
        .unwrap();
    assert_eq!(
        pane.suspension.as_ref().map(|saved| saved.suspension()),
        Some(saved)
    );

    let mut on_core = suspension(SuspendCause::HolderLost, Some(program), None);
    on_core.core_link = Some(crate::pane::CoreTerminalLink {
        session: "herdr".into(),
        address: "t7".into(),
        program: Some(program),
        agent: None,
        launch: None,
        far_pid: None,
        machine_cwd: None,
    });
    let snapshot = capture(&suspended_session(on_core, false));
    let pane = snapshot.workspaces[0].tabs[0]
        .panes
        .values()
        .next()
        .unwrap();
    assert!(pane.core_terminal.is_some());
    assert_eq!(pane.suspension, None, "its link carries its programs");

    let load = |json: &str| -> super::super::snapshot::PaneSnapshot {
        serde_json::from_str(json).expect("the pane loads")
    };
    assert_eq!(load(r#"{"cwd":"/tmp"}"#).suspension, None, "an older file");
    let empty = load(r#"{"cwd":"/tmp","suspension":{}}"#)
        .suspension
        .expect("a record")
        .suspension();
    assert_eq!(
        (empty.cause, empty.program, empty.agent),
        (SuspendCause::PaneJobEnded, None, None),
        "no identity: a program that may run"
    );
    let newer = load(
        r#"{"cwd":"/tmp","suspension":{"cause":"from_a_newer_build","pid":7,"pid_started":3}}"#,
    )
    .suspension
    .expect("a record")
    .suspension();
    assert_eq!(
        (newer.cause, newer.program),
        (
            SuspendCause::PaneJobEnded,
            Some(ProgramIdentity { pid: 7, started: 3 })
        )
    );
}

fn blocked(restored: &Restored) -> Option<crate::terminal::state::ResumeBlock> {
    restored
        .terminal()
        .suspension()
        .expect("the pane comes back suspended")
        .blocked
}

// Fork issue 369: a restart while the old program, or the agent detection
// saw in the pane, still runs brings the pane back suspended, with its
// cause, reason and resume plan, and starts nothing; the next save keeps it
// suspended.
#[tokio::test]
async fn a_restart_keeps_a_pane_suspended_while_its_old_program_runs() {
    let own = own_program().expect("this process has an identity");
    for (program, agent) in [(Some(own), None), (gone_program(), Some(own))] {
        let snapshot = capture(&suspended_session(
            suspension(SuspendCause::PaneJobEnded, program, agent),
            true,
        ));
        let restored = restart(&snapshot, true);
        assert!(!restored.started(), "no second copy");
        assert_eq!(
            blocked(&restored),
            Some(crate::terminal::state::ResumeBlock::StillRuns(own.pid))
        );
        let terminal = restored.terminal();
        assert_eq!(
            terminal.suspension().map(|held| held.cause),
            Some(SuspendCause::PaneJobEnded)
        );
        assert_eq!(terminal.pending_agent_resume_plan, None, "nothing typed");
        assert_eq!(terminal.manual_label.as_deref(), Some("kept"));
        assert_eq!(
            terminal.restore_plan_preview().map(|plan| plan.argv),
            Some(RESUME_ARGV.iter().map(|arg| arg.to_string()).collect()),
            "it resumes by its plan once the program is gone"
        );
        assert_eq!(terminal.state, crate::detect::AgentState::Idle);

        let again = capture(&restored.state);
        let pane = again.workspaces[0].tabs[0].panes.values().next().unwrap();
        assert_eq!(
            pane.suspension
                .as_ref()
                .map(|saved| saved.suspension().program),
            Some(program),
            "saved again"
        );
        restored.shutdown();
    }
}

// Fork issue 369: a pane whose old program cannot be confirmed gone (no
// identity recorded) comes back suspended and starts nothing.
#[tokio::test]
async fn a_restart_keeps_a_pane_suspended_when_its_old_program_cannot_be_confirmed_gone() {
    let snapshot = capture(&suspended_session(
        suspension(SuspendCause::PaneJobEnded, None, None),
        false,
    ));
    let restored = restart(&snapshot, false);
    assert!(!restored.started(), "no second copy");
    assert_eq!(
        blocked(&restored),
        Some(crate::terminal::state::ResumeBlock::CannotConfirm)
    );
    restored.shutdown();
}

// Fork issue 369, the older-file rule: a session saved before the record
// existed says nothing about suspension, so its pane restores as before; a
// core pane is decided by its link, as before.
#[tokio::test]
async fn a_session_saved_without_the_record_restores_its_pane_as_before() {
    let mut snapshot = capture(&suspended_session(
        suspension(SuspendCause::PaneJobEnded, own_program(), None),
        false,
    ));
    for pane in snapshot.workspaces[0].tabs[0].panes.values_mut() {
        pane.suspension = None;
    }
    assert!(!serde_json::to_string(&snapshot)
        .unwrap()
        .contains("suspension"));
    let restored = restart(&snapshot, false);
    assert!(restored.started(), "a fresh shell, as before");
    assert!(!restored.terminal().is_suspended());
    restored.shutdown();
}

// Fork issue 369 (review item 22): a live handoff never starts a suspended
// pane's program twice: the importing server keeps the pane suspended while
// its old program runs, or may.
#[tokio::test]
async fn a_live_handoff_keeps_a_pane_suspended_while_its_old_program_may_run() {
    let own = own_program().expect("this process has an identity");
    for (program, want) in [
        (
            Some(own),
            crate::terminal::state::ResumeBlock::StillRuns(own.pid),
        ),
        (None, crate::terminal::state::ResumeBlock::CannotConfirm),
    ] {
        let snapshot = capture(&suspended_session(
            suspension(SuspendCause::PaneJobEnded, program, None),
            true,
        ));
        let restored = live_handoff(&snapshot);
        assert!(!restored.started(), "no second copy");
        assert_eq!(blocked(&restored), Some(want));
        assert_eq!(restored.terminal().pending_agent_resume_plan, None);
        restored.shutdown();
    }
}

/// A tab with two panes that name one agent session, `suspended[i]`
/// suspending the pane at layout position `i` while this test process (its
/// old program) runs.
fn two_panes_one_session(suspended: [bool; 2]) -> AppState {
    let mut state = AppState::test_new();
    state.workspaces = vec![crate::workspace::Workspace::test_new("one-session")];
    state.active = Some(0);
    state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
    state.ensure_test_terminals();
    let panes = state.workspaces[0].tabs[0].layout.pane_ids();
    assert_eq!(panes.len(), 2);
    for (pane_id, suspend) in panes.into_iter().zip(suspended) {
        let terminal_id = state.workspaces[0].terminal_id(pane_id).cloned().unwrap();
        let terminal = state.terminals.get_mut(&terminal_id).unwrap();
        terminal.launch_argv = Some(vec!["/bin/sh".into()]);
        terminal.restore_reported_resume(crate::agent_resume::ReportedAgentResume {
            source: "herdr-test".into(),
            agent: "claude".into(),
            argv: RESUME_ARGV.iter().map(|arg| arg.to_string()).collect(),
        });
        if suspend {
            assert!(state.suspend_pane(
                pane_id,
                std::time::Instant::now(),
                suspension(SuspendCause::PaneJobEnded, own_program(), None),
            ));
        }
    }
    state.assert_invariants_for_test();
    state
}

/// The restored tab's terminals, in layout order.
fn layout_terminals(restored: &Restored) -> Vec<&TerminalState> {
    let workspace = &restored.state.workspaces[0];
    workspace.tabs[0]
        .layout
        .pane_ids()
        .into_iter()
        .map(|pane_id| &restored.state.terminals[workspace.terminal_id(pane_id).unwrap()])
        .collect()
}

// Fork issue 369: a pane held suspended because its old agent may still run
// keeps that agent's session from every other pane, whatever the pane
// order: an ordinary pane that names the same session, before or after it
// in the layout, gets no plan to resume it, on a restart and on a live
// handoff.
#[tokio::test]
async fn a_held_pane_keeps_its_agent_session_from_a_pane_before_or_after_it() {
    for held_at in [0, 1] {
        let mut suspended = [false; 2];
        suspended[held_at] = true;
        let snapshot = capture(&two_panes_one_session(suspended));
        for restored in [restart(&snapshot, true), live_handoff(&snapshot)] {
            let terminals = layout_terminals(&restored);
            let (held, ordinary) = (terminals[held_at], terminals[1 - held_at]);
            assert!(held.is_suspended(), "held at {held_at}");
            assert!(
                held.restore_plan_preview().is_some(),
                "held at {held_at}: the held pane keeps its plan"
            );
            assert!(!ordinary.is_suspended(), "held at {held_at}");
            assert_eq!(
                ordinary.pending_agent_resume_plan, None,
                "held at {held_at}: no second copy of the agent"
            );
            assert_eq!(
                ordinary.restore_plan_preview(),
                None,
                "held at {held_at}: no plan to resume it later"
            );
            restored.shutdown();
        }
    }
}

// Fork issue 369: of two held panes that name one agent session, only one
// keeps the plan, so they never both resume it once their old programs are
// gone.
#[tokio::test]
async fn two_held_panes_that_name_one_session_keep_one_plan() {
    let snapshot = capture(&two_panes_one_session([true, true]));
    for restored in [restart(&snapshot, true), live_handoff(&snapshot)] {
        let terminals = layout_terminals(&restored);
        assert!(terminals.iter().all(|terminal| terminal.is_suspended()));
        assert!(
            terminals
                .iter()
                .all(|terminal| restored.runtimes.get(&terminal.id).is_none()),
            "nothing started"
        );
        assert_eq!(
            terminals
                .iter()
                .filter(|terminal| terminal.restore_plan_preview().is_some())
                .count(),
            1,
            "one plan for the session"
        );
        restored.shutdown();
    }
}
