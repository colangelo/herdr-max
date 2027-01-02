//! What the answers about agents need to show the command that resumes one.
//!
//! Programs ask for the list of agents all the time, and each answer read the
//! screen and the transcript of every Claude pane on the server's loop (fork
//! issue 671). Here both are kept until they change.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use crate::terminal::{TerminalId, TerminalRuntimeInputIdentity, TerminalRuntimeRegistry};

#[derive(Default)]
pub(crate) struct ResumePreviews {
    pub(super) transcripts: crate::agent_resume::TranscriptMemory,
    footers: Mutex<HashMap<TerminalId, Footer>>,
}

/// The model and effort in the status line of a Claude pane.
struct Footer {
    /// A terminal can get another runtime, which counts from the start.
    runtime: TerminalRuntimeInputIdentity,
    revision: Option<u64>,
    profile: Option<(String, String)>,
}

impl ResumePreviews {
    pub(super) fn footer(
        &self,
        id: &TerminalId,
        runtimes: &TerminalRuntimeRegistry,
    ) -> Option<(String, String)> {
        let runtime = runtimes.get(id)?;
        let mut footers = self.footers.lock().unwrap_or_else(PoisonError::into_inner);
        let known = footers
            .get(id)
            .filter(|known| runtime.has_input_identity(&known.runtime));
        let Some((text, revision)) =
            runtime.detection_text_after(known.and_then(|known| known.revision))
        else {
            return known.and_then(|known| known.profile.clone());
        };
        if !footers.contains_key(id) {
            footers.retain(|id, _| runtimes.get(id).is_some());
        }
        let profile = crate::agent_resume::claude_footer_profile(&text);
        let footer = Footer {
            runtime: runtime.input_identity(),
            revision,
            profile: profile.clone(),
        };
        footers.insert(id.clone(), footer);
        profile
    }
}

#[cfg(test)]
mod tests {
    use crate::agent_resume::{AgentLaunchFlags, AgentSessionRef, PersistedAgentSession};
    use crate::app::App;
    use crate::terminal::TerminalRuntime;

    const SCREEN: &[u8] = b"\x1b[H\x1b[2J> \r\n| Opus 5.5 | \xe2\x9a\xa1high |";

    /// An app with one Claude pane that has a session but no hook report.
    fn app_with_claude() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("claude")];
        app.state.ensure_test_terminals();
        let terminal = app.state.terminals.values_mut().next().unwrap();
        terminal.set_detected_state(
            Some(crate::detect::Agent::Claude),
            crate::detect::AgentState::Idle,
        );
        terminal.set_persisted_agent_session(PersistedAgentSession {
            source: "herdr:claude".into(),
            agent: "claude".into(),
            session_ref: AgentSessionRef::id("s671").unwrap(),
        });
        terminal.restore_agent_launch(AgentLaunchFlags {
            agent: "claude".into(),
            flags: Vec::new(),
            started_at_ms: None,
            env: vec!["CLAUDE_CONFIG_DIR=/nonexistent/herdr-671".into()],
        });
        let id = terminal.id.clone();
        let runtime = TerminalRuntime::test_with_scrollback_bytes(60, 5, 0, SCREEN);
        app.terminal_runtimes.insert(id, runtime);
        app
    }

    fn runtime(app: &App) -> &TerminalRuntime {
        app.terminal_runtimes.values().next().unwrap()
    }

    /// The command for the agent in a list, and the screens read for it.
    fn listed(app: &App) -> (String, usize) {
        let before = runtime(app).test_detection_text_reads();
        let agents = app.collect_agent_infos();
        let session = agents[0].agent_session.as_ref().unwrap();
        // Without the config directory in front.
        let argv = session.restore_argv.as_ref().unwrap()[2..].join(" ");
        let reads = runtime(app).test_detection_text_reads() - before;
        (argv, reads)
    }

    #[tokio::test]
    async fn a_list_reads_only_the_screens_that_changed() {
        let mut app = app_with_claude();
        let opus = "claude --resume s671 --model claude-opus-5-5 --effort high";
        assert_eq!(listed(&app), (opus.into(), 1));
        assert_eq!(listed(&app), (opus.into(), 0));
        assert_eq!(listed(&app), (opus.into(), 0));

        runtime(&app).test_process_pty_bytes(b"\x1b[1Gwait");
        assert_eq!(
            listed(&app),
            (
                opus.replace(" --model claude-opus-5-5 --effort high", ""),
                1
            )
        );
        runtime(&app).test_process_pty_bytes("\x1b[2K\x1b[1G| Sonnet 5.5 | ⚡low |".as_bytes());
        let sonnet = "claude --resume s671 --model claude-sonnet-5-5 --effort low";
        assert_eq!(listed(&app), (sonnet.into(), 1));
        assert_eq!(listed(&app), (sonnet.into(), 0));

        // A new runtime of the same terminal counts its changes from the start.
        let id = app.terminal_runtimes.iter().next().unwrap().0.clone();
        let next = TerminalRuntime::test_with_scrollback_bytes(60, 5, 0, SCREEN);
        next.test_process_pty_bytes(b"\x1b[H");
        next.test_process_pty_bytes(b"\x1b[H");
        app.terminal_runtimes.insert(id, next);
        assert_eq!(listed(&app), (opus.into(), 1));
    }
}
