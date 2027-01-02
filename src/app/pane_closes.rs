//! Ends the programs of closed and respawned panes beside the server's main loop.
//!
//! Ending one takes about 25 ms (list its session, ask herdr-core, signal,
//! look until all are gone), and 10 s when herdr-core hangs. The pane leaves
//! the layout at once; its program ends on a thread of its own. Who must know
//! that the programs are gone waits on [`StartedCloses`], off the main loop:
//! the answer to an API close, a worktree's removal, and the server's end.
//!
//! An agent's respawn starts its new program only after the old one ended, or two
//! agents would hold one session: [`App::end_before_agent_starts`].

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::app::App;
use crate::events::AppEvent;
use crate::terminal::{TerminalId, TerminalRuntime};

/// Longer than any close takes: with a hanging herdr-core three calls of 5 s,
/// then 0.25 s after each of three signals. Nobody waits for one that is
/// older, so a close that never ends blocks no handoff and no server's end
/// for good.
const LONGEST_CLOSE: Duration = Duration::from_secs(20);

/// One pane's program on its way out, or the start of an agent after that.
struct Close {
    /// The start of a respawned agent: only the answer to its call waits for it.
    is_start: bool,
    /// Its herdr-core terminal (session, address): no orphan while it ends.
    core_terminal: Option<(String, String)>,
    /// From here on nobody waits for it.
    given_up_at: Instant,
    ended: Mutex<bool>,
    changed: Condvar,
}

impl Close {
    fn has_ended(&self) -> bool {
        *self.ended.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for its end, until `deadline` at most. False when it still runs
    /// then and is worth another wait.
    fn wait_until(&self, deadline: Instant) -> bool {
        let deadline = deadline.min(self.given_up_at);
        let mut ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
        while !*ended {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Instant::now() >= self.given_up_at;
            }
            ended = self
                .changed
                .wait_timeout(ended, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// Says that the close is over, also when its thread unwinds.
struct Ending(Arc<Close>);

impl Drop for Ending {
    fn drop(&mut self) {
        *self.0.ended.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.0.changed.notify_all();
    }
}

/// Sends its event also when its thread unwinds.
struct Then {
    events: tokio::sync::mpsc::Sender<AppEvent>,
    event: Option<AppEvent>,
}

impl Drop for Then {
    fn drop(&mut self) {
        if let Some(event) = self.event.take() {
            let _ = self.events.blocking_send(event);
        }
    }
}

/// An agent's pane whose old program still ends.
struct WaitingAgent {
    rows: u16,
    cols: u16,
    _start: Ending,
}

/// The closes that run now.
#[derive(Default)]
pub(crate) struct PaneCloses {
    running: Vec<Arc<Close>>,
    waiting_agents: HashMap<TerminalId, WaitingAgent>,
}

/// A point in time between closes ([`PaneCloses::mark`]).
pub(crate) struct ClosesMark(Vec<Arc<Close>>);

/// Some closes, for a thread that waits for them.
pub(crate) struct StartedCloses(Vec<Arc<Close>>);

impl StartedCloses {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Waits until each of them ended, at most `limit`; how many still run,
    /// those nobody waits for any more left out.
    pub(crate) fn wait(&self, limit: Duration) -> usize {
        let deadline = Instant::now() + limit;
        self.0
            .iter()
            .filter(|close| !close.wait_until(deadline))
            .count()
    }

    /// As long as a close can take.
    pub(crate) fn wait_for_all(&self) {
        self.wait(LONGEST_CLOSE);
        let running = self.0.iter().filter(|close| !close.has_ended()).count();
        if running > 0 {
            tracing::warn!(
                running,
                "closed panes' programs still run; nobody waits any longer"
            );
        }
    }
}

impl PaneCloses {
    fn forget_ended(&mut self) {
        self.running.retain(|close| !close.has_ended());
    }

    pub(crate) fn mark(&mut self) -> ClosesMark {
        self.forget_ended();
        ClosesMark(self.running.clone())
    }

    /// The closes started after `mark`.
    pub(crate) fn since(&self, mark: &ClosesMark) -> StartedCloses {
        let before = |close: &Arc<Close>| mark.0.iter().any(|old| Arc::ptr_eq(old, close));
        StartedCloses(
            self.running
                .iter()
                .filter(|close| !before(close))
                .cloned()
                .collect(),
        )
    }

    /// Every program that still ends.
    pub(crate) fn all(&self) -> StartedCloses {
        let programs = self.running.iter().filter(|close| !close.is_start);
        StartedCloses(programs.cloned().collect())
    }

    /// Whether the agent of `terminal_id` starts once its old program ended.
    /// Nothing else may start one there meanwhile.
    pub(crate) fn agent_waits(&self, terminal_id: &TerminalId) -> bool {
        self.waiting_agents.contains_key(terminal_id)
    }

    fn add(&mut self, is_start: bool, core_terminal: Option<(String, String)>) -> Ending {
        self.forget_ended();
        let close = Arc::new(Close {
            is_start,
            core_terminal,
            given_up_at: Instant::now() + LONGEST_CLOSE,
            ended: Mutex::new(false),
            changed: Condvar::new(),
        });
        self.running.push(Arc::clone(&close));
        Ending(close)
    }

    /// Adds a close that never ends and that nobody waits for after `patience`.
    #[cfg(test)]
    pub(crate) fn add_endless(&mut self, patience: Duration) {
        self.running.push(Arc::new(Close {
            is_start: false,
            core_terminal: None,
            given_up_at: Instant::now() + patience,
            ended: Mutex::new(false),
            changed: Condvar::new(),
        }));
    }

    /// The herdr-core terminals (session, address) being ended now.
    pub(crate) fn core_terminals(&self) -> impl Iterator<Item = (String, String)> + '_ {
        self.running
            .iter()
            .filter(|close| !close.has_ended())
            .filter_map(|close| close.core_terminal.clone())
    }
}

/// The server ends only after the closes: a thread cut short would leave a
/// closed pane's program running with no pane.
impl Drop for PaneCloses {
    fn drop(&mut self) {
        self.all().wait_for_all();
    }
}

impl App {
    /// Ends the program of a pane that is closed, or that runs another one now,
    /// beside the main loop.
    pub(crate) fn end_closed_runtime(&mut self, runtime: TerminalRuntime) {
        self.end_runtime(runtime, None);
    }

    /// Ends the old program of an agent's pane beside the main loop, and starts
    /// the agent after that. The answer to the call waits for the start.
    pub(super) fn end_before_agent_starts(
        &mut self,
        runtime: TerminalRuntime,
        terminal_id: TerminalId,
        (rows, cols): (u16, u16),
    ) {
        let waiting = WaitingAgent {
            rows,
            cols,
            _start: self.pane_closes.add(true, None),
        };
        self.pane_closes
            .waiting_agents
            .insert(terminal_id.clone(), waiting);
        self.end_runtime(runtime, Some(AppEvent::AgentCanStart { terminal_id }));
    }

    /// The old program of an agent's pane ended.
    pub(super) fn agent_can_start(&mut self, terminal_id: &TerminalId) {
        // Dropped only after the start: it lets the answer go.
        let Some(waited) = self.pane_closes.waiting_agents.remove(terminal_id) else {
            return;
        };
        self.start_respawned_agent(terminal_id, (waited.rows, waited.cols), true);
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
    }

    fn end_runtime(&mut self, runtime: TerminalRuntime, then: Option<AppEvent>) {
        let core_terminal = runtime.core_terminal();
        let core_terminal = core_terminal.map(|link| (link.session, link.address));
        let ending = self.pane_closes.add(false, core_terminal);
        let events = self.event_tx.clone();
        let then = Then {
            events: events.clone(),
            event: then,
        };
        let started = crate::thread_spawn::spawn_named_with(
            "herdr-pane-close",
            (runtime, ending, then),
            move |(runtime, ending, then)| {
                let unended = runtime.shutdown();
                // First the word that it is over: this thread may wait for
                // room in the event queue, and nobody waits for that.
                drop(ending);
                if let Some(program) = unended {
                    let _ = events.blocking_send(AppEvent::CoreProgramUnended(program));
                }
                drop(then);
            },
        );
        if let Err(((runtime, _ending, mut then), err)) = started {
            tracing::warn!(err = %err, "no thread for a pane's close; the main loop ends its program");
            let unended = runtime.shutdown();
            self.report_unended_core_program(unended);
            if let Some(AppEvent::AgentCanStart { terminal_id }) = then.event.take() {
                self.agent_can_start(&terminal_id);
            }
        }
    }

    /// Sends the answer to an API call, once the programs of the panes it
    /// closed (since `mark`) are gone, as a caller that reuses a port or a
    /// folder of theirs expects.
    pub(crate) fn answer_after_closes(
        &self,
        mark: &ClosesMark,
        respond_to: std::sync::mpsc::Sender<String>,
        response: String,
    ) {
        let closes = self.pane_closes.since(mark);
        if closes.is_empty() {
            let _ = respond_to.send(response);
            return;
        }
        let waiting = crate::thread_spawn::spawn_named_with(
            "herdr-close-answer",
            (closes, respond_to, response),
            |(closes, respond_to, response)| {
                closes.wait_for_all();
                let _ = respond_to.send(response);
            },
        );
        if let Err(((_, respond_to, response), err)) = waiting {
            tracing::warn!(err = %err, "a close is answered before its programs are gone");
            let _ = respond_to.send(response);
        }
    }
}
