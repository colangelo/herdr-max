//! `pane.scroll_to_last_answer` (fork issue 325,
//! https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/325).
//!
//! An agent such as Claude Code owns the alternate screen, so herdr has no
//! scrollback to jump in. This steers the agent's own scrolling instead and
//! reads its screen after every step: to the bottom, page up until the last
//! submitted prompt shows, then down until the first answer line after it is
//! the top content row. What a prompt and an answer look like comes from the
//! agent manifest's `[answer_anchor]`. The headless loop polls it like an
//! alternate-screen history read.

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use bytes::Bytes;
use tracing::debug;

use crate::api::schema::{
    ErrorBody, ErrorResponse, PaneApplicationScrollIntent as Intent, ResponseResult,
    SuccessResponse,
};
use crate::detect::answer_anchor::{row_key, AnswerAnchor};
use crate::terminal::{TerminalId, TerminalRuntime};

/// Output quiet time after a redraw before the screen counts as settled.
const OUTPUT_QUIET: Duration = Duration::from_millis(10);
/// A step whose view has not moved in this time did not move it. Claude
/// Code took ~110 ms to draw a jump from the top of a 160-row transcript to
/// its bottom, and a busy agent redraws its spinner meanwhile, so a redraw
/// alone does not end a step: the top of the view has to change.
const STEP_TIMEOUT: Duration = Duration::from_millis(300);
/// Claude Code speeds up wheel notches that come closer than ~50 ms apart
/// (measured: 6 notches 20 ms apart moved 8 rows, 50 ms apart 6 rows), so
/// notches are spaced so one notch is one row.
const WHEEL_GAP: Duration = Duration::from_millis(70);
const MAX_DURATION: Duration = Duration::from_secs(10);
/// Page-ups that move nothing before the view counts as at its top.
const SEARCH_TOP_STALLED_STEPS: u8 = 2;
/// Upward notches that look for an overshot row before giving up.
const MAX_RECOVER_STEPS: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Bottom,
    PageUp,
    PageDown,
    WheelDown,
    WheelUp,
}

impl Step {
    fn is_wheel(self) -> bool {
        matches!(self, Self::WheelDown | Self::WheelUp)
    }
}

/// The row being brought to the top: its text and where it was last seen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    key: String,
    row: usize,
    /// The prompt row, held until its answer's first line shows below it.
    prompt: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Bottom,
    Search {
        stalled: u8,
    },
    Align(Target),
    Recover {
        target: Target,
        steps: u8,
    },
    /// Back to the bottom after finding no prompt.
    Return,
}

enum Settled {
    Waiting,
    Screen { text: String },
}

pub(crate) struct PendingAnswerScroll {
    pub(crate) terminal_id: TerminalId,
    request_id: String,
    respond_to: mpsc::Sender<String>,
    anchor: Arc<AnswerAnchor>,
    dims: Option<(u16, u16)>,
    phase: Phase,
    previous: String,
    started_at: Instant,
    next_poll_at: Instant,
    step_deadline: Instant,
    output_quiet_until: Option<Instant>,
    observed_content_seq: u64,
    step_observed_output: bool,
    synchronized_redraw_pending: bool,
    /// A wheel notch waiting for its gap after the previous one.
    queued: Option<Step>,
    last_wheel_at: Option<Instant>,
    steps: u32,
}

pub(crate) type PollOutcome = Option<PendingAnswerScroll>;

impl PendingAnswerScroll {
    /// Sends the jump to the bottom. An error is the response to send now.
    pub(crate) fn start(
        terminal_id: TerminalId,
        request_id: String,
        respond_to: mpsc::Sender<String>,
        anchor: Arc<AnswerAnchor>,
        runtime: &TerminalRuntime,
        now: Instant,
    ) -> Result<Self, (mpsc::Sender<String>, String)> {
        let mut pending = Self {
            terminal_id,
            request_id,
            respond_to,
            anchor,
            dims: runtime.terminal_dimensions(),
            phase: Phase::Bottom,
            previous: runtime.detection_text(),
            started_at: now,
            next_poll_at: now,
            step_deadline: now,
            output_quiet_until: None,
            observed_content_seq: runtime.content_seq(),
            step_observed_output: false,
            synchronized_redraw_pending: false,
            queued: None,
            last_wheel_at: None,
            steps: 0,
        };
        if let Err(message) = pending.send(runtime, Step::Bottom, now) {
            let response = error_response(&pending.request_id, "pane_scroll_failed", &message);
            return Err((pending.respond_to, response));
        }
        Ok(pending)
    }

    pub(crate) fn next_deadline(&self) -> Instant {
        self.output_quiet_until.unwrap_or(self.next_poll_at)
    }

    /// Ends the scroll because the pane changed under it.
    pub(crate) fn abort(self, reason: &str) {
        self.fail("interrupted", reason);
    }

    pub(crate) fn poll(mut self, runtime: Option<&TerminalRuntime>, now: Instant) -> PollOutcome {
        let Some(runtime) = runtime else {
            self.fail("interrupted", "the pane closed");
            return None;
        };
        if !runtime.alternate_screen_active() {
            self.fail("interrupted", "the pane left the alternate screen");
            return None;
        }
        if runtime.terminal_dimensions() != self.dims {
            self.fail("interrupted", "the pane changed size");
            return None;
        }
        if now.duration_since(self.started_at) >= MAX_DURATION {
            if matches!(self.phase, Phase::Search { .. }) {
                let _ = self.send(runtime, Step::Bottom, now);
            }
            self.fail("timeout", "the last answer was not reached in time");
            return None;
        }
        if let Some(step) = self.queued {
            let due = self.wheel_due(now);
            if now < due {
                self.next_poll_at = due;
                return Some(self);
            }
            self.queued = None;
            return self.send_or_fail(runtime, step, now);
        }
        let text = match self.settle(runtime, now) {
            Settled::Waiting => return Some(self),
            Settled::Screen { text } => text,
        };
        let previous = std::mem::replace(&mut self.previous, text);
        let rows = self.anchor.content_rows(&self.previous);
        let moved = self.top_half_moved(&previous, &rows);
        // Owned rows: the phases below take `self` by value.
        let owned: Vec<String> = rows.iter().map(|row| (*row).to_string()).collect();
        let rows: Vec<&str> = owned.iter().map(String::as_str).collect();
        debug!(
            terminal_id = %self.terminal_id,
            phase = ?self.phase,
            moved,
            steps = self.steps,
            "answer scroll step settled"
        );
        match std::mem::replace(&mut self.phase, Phase::Bottom) {
            Phase::Bottom => self.search(runtime, &rows, 0, now),
            Phase::Search { stalled } => {
                let stalled = if moved { 0 } else { stalled.saturating_add(1) };
                self.search(runtime, &rows, stalled, now)
            }
            Phase::Align(target) => {
                match self.anchor.follow_row(&rows, &target.key, target.row, true) {
                    // The row did not move: the view is at its bottom and
                    // the whole answer shows.
                    Some(row) if row == target.row => self.succeed(),
                    Some(row) => self.align(runtime, &rows, Target { row, ..target }, now),
                    None => self.recover(runtime, target, 0, now),
                }
            }
            Phase::Recover { target, steps } => {
                match self.anchor.follow_row(
                    &rows,
                    &target.key,
                    self.anchor.pinned_top_rows(),
                    false,
                ) {
                    Some(row) => self.align(runtime, &rows, Target { row, ..target }, now),
                    None if moved && steps < MAX_RECOVER_STEPS => {
                        self.recover(runtime, target, steps, now)
                    }
                    // Best effort: the start is within a notch or two.
                    None => self.succeed(),
                }
            }
            Phase::Return => {
                self.fail(
                    "answer_not_found",
                    "no submitted prompt was found in the transcript",
                );
                None
            }
        }
    }

    fn search(
        mut self,
        runtime: &TerminalRuntime,
        rows: &[&str],
        stalled: u8,
        now: Instant,
    ) -> PollOutcome {
        let at_top = stalled >= SEARCH_TOP_STALLED_STEPS;
        // At the top of the transcript nothing is pinned over the first rows.
        if let Some(turn) = self.anchor.last_turn(rows, at_top) {
            let target = match turn.answer_row {
                Some(row) => Target {
                    key: row_key(rows[row]),
                    row,
                    prompt: false,
                },
                None => Target {
                    key: row_key(rows[turn.prompt_row]),
                    row: turn.prompt_row,
                    prompt: true,
                },
            };
            return self.align(runtime, rows, target, now);
        }
        if at_top {
            self.phase = Phase::Return;
            return self.send_or_fail(runtime, Step::Bottom, now);
        }
        self.phase = Phase::Search { stalled };
        self.send_or_fail(runtime, Step::PageUp, now)
    }

    fn align(
        mut self,
        runtime: &TerminalRuntime,
        rows: &[&str],
        mut target: Target,
        now: Instant,
    ) -> PollOutcome {
        if target.prompt {
            if let Some(answer) = self.anchor.answer_after(rows, target.row) {
                target = Target {
                    key: row_key(rows[answer]),
                    row: answer,
                    prompt: false,
                };
            }
        }
        let top = self.anchor.pinned_top_rows();
        if target.row <= top {
            // A prompt at the top whose answer is still below the screen is
            // as far as one screen goes.
            return self.succeed();
        }
        let distance = target.row - top;
        // Claude Code's page is half its viewport; a page only when it
        // cannot carry the row past the top.
        let half_screen = usize::from(self.dims.map_or(0, |(rows, _)| rows)) / 2;
        let step = if half_screen > 0 && distance >= half_screen + 2 {
            Step::PageDown
        } else {
            Step::WheelDown
        };
        self.phase = Phase::Align(target);
        self.send_or_fail(runtime, step, now)
    }

    fn recover(
        mut self,
        runtime: &TerminalRuntime,
        target: Target,
        steps: u8,
        now: Instant,
    ) -> PollOutcome {
        self.phase = Phase::Recover {
            target,
            steps: steps.saturating_add(1),
        };
        self.send_or_fail(runtime, Step::WheelUp, now)
    }

    /// Whether the upper half of the scrolling rows changed. A busy agent
    /// redraws its spinner and timer near the bottom on its own; only the
    /// top shows that a scroll moved the view.
    fn top_half_moved(&self, previous: &str, rows: &[&str]) -> bool {
        let before = self.anchor.content_rows(previous);
        let end = rows.len().max(before.len()).div_ceil(2);
        let top = self.anchor.pinned_top_rows().min(end);
        (top..end).any(|index| before.get(index) != rows.get(index))
    }

    fn wheel_due(&self, now: Instant) -> Instant {
        self.last_wheel_at.map_or(now, |last| last + WHEEL_GAP)
    }

    fn send_or_fail(mut self, runtime: &TerminalRuntime, step: Step, now: Instant) -> PollOutcome {
        if step.is_wheel() && now < self.wheel_due(now) {
            self.queued = Some(step);
            self.next_poll_at = self.wheel_due(now);
            return Some(self);
        }
        match self.send(runtime, step, now) {
            Ok(()) => Some(self),
            Err(message) => {
                self.fail("pane_scroll_failed", &message);
                None
            }
        }
    }

    fn send(&mut self, runtime: &TerminalRuntime, step: Step, now: Instant) -> Result<(), String> {
        let intent = match step {
            Step::Bottom => self.anchor.bottom_intent(),
            Step::PageUp => Intent::PageUp,
            Step::PageDown => Intent::PageDown,
            Step::WheelDown => Intent::WheelDown,
            Step::WheelUp => Intent::WheelUp,
        };
        let bytes = runtime
            .encode_application_scroll(intent, 1)
            .filter(|bytes| !bytes.is_empty())
            .ok_or_else(|| "the application takes no scroll input".to_string())?;
        // The person asked for it: this is input to the pane.
        runtime
            .try_send_bytes(Bytes::from(bytes))
            .map_err(|err| err.to_string())?;
        if step.is_wheel() {
            self.last_wheel_at = Some(now);
        }
        self.steps = self.steps.saturating_add(1);
        self.observed_content_seq = runtime.content_seq();
        self.step_observed_output = false;
        self.output_quiet_until = None;
        self.synchronized_redraw_pending = false;
        self.next_poll_at = now + STEP_TIMEOUT;
        self.step_deadline = self.next_poll_at;
        Ok(())
    }

    /// The screen once the last step's redraw is over, or after the step
    /// timeout when nothing redrew.
    fn settle(&mut self, runtime: &TerminalRuntime, now: Instant) -> Settled {
        let content_seq = runtime.content_seq();
        if content_seq != self.observed_content_seq {
            self.observed_content_seq = content_seq;
            self.step_observed_output = true;
            if self.synchronized_redraw_pending && !runtime.synchronized_output_active() {
                self.synchronized_redraw_pending = false;
                self.output_quiet_until = None;
            } else {
                self.output_quiet_until = Some(now + OUTPUT_QUIET);
                return Settled::Waiting;
            }
        }
        if self.output_quiet_until.is_some_and(|quiet| now < quiet) {
            return Settled::Waiting;
        }
        self.output_quiet_until = None;
        if runtime.synchronized_output_active() {
            self.synchronized_redraw_pending = true;
            self.next_poll_at = now + OUTPUT_QUIET;
            return Settled::Waiting;
        }
        if !self.step_observed_output && now < self.step_deadline {
            return Settled::Waiting;
        }
        let before = runtime.content_seq();
        let text = runtime.detection_text();
        if runtime.content_seq() != before {
            self.observed_content_seq = before;
            self.next_poll_at = now + OUTPUT_QUIET;
            return Settled::Waiting;
        }
        let rows = self.anchor.content_rows(&text);
        if now < self.step_deadline && !self.top_half_moved(&self.previous, &rows) {
            // A redraw that left the view where it was: the scroll has not
            // landed yet.
            self.step_observed_output = false;
            self.next_poll_at = (now + OUTPUT_QUIET).min(self.step_deadline);
            return Settled::Waiting;
        }
        Settled::Screen { text }
    }

    fn succeed(self) -> PollOutcome {
        debug!(
            terminal_id = %self.terminal_id,
            steps = self.steps,
            elapsed_ms = self.started_at.elapsed().as_millis() as u64,
            "answer scroll reached the last answer"
        );
        let response = serde_json::to_string(&SuccessResponse {
            id: self.request_id,
            result: ResponseResult::Ok {},
        })
        .unwrap_or_default();
        let _ = self.respond_to.send(response);
        None
    }

    fn fail(self, code: &str, message: &str) {
        debug!(
            terminal_id = %self.terminal_id,
            code,
            steps = self.steps,
            "answer scroll ended without the last answer"
        );
        let _ = self
            .respond_to
            .send(error_response(&self.request_id, code, message));
    }
}

pub(crate) fn error_response(id: &str, code: &str, message: &str) -> String {
    serde_json::to_string(&ErrorResponse {
        id: id.to_string(),
        error: ErrorBody {
            code: code.into(),
            message: message.into(),
        },
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: usize = 20;

    /// The anchor the scroll tests use, parsed from a local manifest through
    /// the real loader: one prompt pattern, one answer pattern, one pinned row.
    fn test_anchor() -> Arc<AnswerAnchor> {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let old_config = std::env::var_os("XDG_CONFIG_HOME");
        let dir =
            std::env::temp_dir().join(format!("herdr-answer-scroll-anchor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("XDG_CONFIG_HOME", &dir);
        let path = crate::config::config_dir()
            .join("agent-detection")
            .join("codex.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"
id = "codex"

[[rules]]
id = "test"
state = "idle"
contains = ["ready"]

[answer_anchor]
region = "above_prompt_box"
prompt_line_regex = ['^> \S']
answer_line_regex = ['^\* ']
pinned_top_rows = 1
bottom = "ctrl_end"
"#,
        )
        .unwrap();
        crate::detect::manifest::reload_manifests();
        let anchor = crate::detect::manifest::answer_anchor(crate::detect::Agent::Codex);
        match old_config {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        crate::detect::manifest::reload_manifests();
        let _ = std::fs::remove_dir_all(&dir);
        anchor.expect("the test manifest declares an answer anchor")
    }

    /// A made-up app in the shape measured on Claude Code: a scrolled view
    /// pins the prompt of the turn at its top on row 0 and overlays a pill
    /// on its last row; PageUp/PageDown move half the view, a wheel notch
    /// one row; the prompt box sits under two rules.
    struct FakeApp {
        lines: Vec<String>,
        offset: usize,
        intents: Vec<(Vec<u8>, Intent)>,
        sent: Vec<(Intent, Instant)>,
    }

    impl FakeApp {
        fn new(lines: Vec<String>, runtime: &TerminalRuntime) -> Self {
            runtime.test_process_pty_bytes(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h");
            let intents = [
                Intent::PageUp,
                Intent::PageDown,
                Intent::WheelUp,
                Intent::WheelDown,
                Intent::CtrlEnd,
            ]
            .into_iter()
            .map(|intent| {
                (
                    runtime
                        .encode_application_scroll(intent, 1)
                        .expect("encodes"),
                    intent,
                )
            })
            .collect();
            let app = Self {
                lines,
                offset: 0,
                intents,
                sent: Vec::new(),
            };
            app.draw(runtime);
            app
        }

        fn max_offset(&self) -> usize {
            self.lines.len().saturating_sub(VIEW)
        }

        fn top(&self) -> usize {
            self.lines.len().saturating_sub(VIEW + self.offset)
        }

        fn draw(&self, runtime: &TerminalRuntime) {
            let top = self.top();
            let mut rows: Vec<String> =
                self.lines[top..(top + VIEW).min(self.lines.len())].to_vec();
            if self.offset > 0 {
                if let Some(pinned) = self.lines[..=top]
                    .iter()
                    .rev()
                    .find(|line| line.starts_with("> "))
                {
                    rows[0] = pinned.clone();
                }
                if let Some(last) = rows.last_mut() {
                    last.push_str("          Jump to bottom");
                }
            }
            rows.extend(["────".to_string(), ">".to_string(), "────".to_string()]);
            let mut bytes = b"\x1b[2J\x1b[H".to_vec();
            bytes.extend_from_slice(rows.join("\r\n").as_bytes());
            runtime.test_process_pty_bytes(&bytes);
        }

        fn apply(&mut self, bytes: &[u8], now: Instant, runtime: &TerminalRuntime) {
            let intent = self
                .intents
                .iter()
                .find(|(encoded, _)| encoded.as_slice() == bytes)
                .map(|(_, intent)| *intent)
                .expect("a known scroll intent");
            self.sent.push((intent, now));
            let before = self.offset;
            self.offset = match intent {
                Intent::PageUp => (self.offset + VIEW / 2).min(self.max_offset()),
                Intent::PageDown => self.offset.saturating_sub(VIEW / 2),
                Intent::WheelUp => (self.offset + 1).min(self.max_offset()),
                Intent::WheelDown => self.offset.saturating_sub(1),
                _ => 0,
            };
            if self.offset != before {
                self.draw(runtime);
            }
        }

        fn row(&self, row: usize) -> &str {
            &self.lines[self.top() + row]
        }
    }

    fn transcript(last_answer_lines: usize) -> Vec<String> {
        let mut lines = vec!["banner".to_string(), String::new()];
        lines.push("> first question".into());
        lines.push(String::new());
        lines.push("* first answer".into());
        lines.extend((0..30).map(|index| format!("  old {index}")));
        lines.push(String::new());
        lines.push("> last question".into());
        lines.push("  wrapped".into());
        lines.push(String::new());
        lines.push("* the last answer starts".into());
        lines.extend((0..last_answer_lines).map(|index| format!("  new {index}")));
        lines.push("* a later tool block".into());
        lines.extend((0..8).map(|index| format!("  tail {index}")));
        lines
    }

    /// Runs the scroll against the app until it answers.
    fn run(
        app: &mut FakeApp,
        runtime: &TerminalRuntime,
        input: &mut tokio::sync::mpsc::Receiver<Bytes>,
    ) -> String {
        let (respond_to, response_rx) = mpsc::channel();
        let mut now = Instant::now();
        let anchor = test_anchor();
        let mut pending = match PendingAnswerScroll::start(
            TerminalId::alloc(),
            "req".into(),
            respond_to,
            anchor,
            runtime,
            now,
        ) {
            Ok(pending) => Some(pending),
            Err((_, response)) => return response,
        };
        for _ in 0..2000 {
            while let Ok(bytes) = input.try_recv() {
                app.apply(&bytes, now, runtime);
            }
            let Some(current) = pending.take() else {
                break;
            };
            pending = current.poll(Some(runtime), now);
            now += Duration::from_millis(5);
        }
        response_rx
            .recv_timeout(Duration::from_millis(50))
            .expect("a response")
    }

    fn with_app(lines: Vec<String>, offset: usize, check: impl FnOnce(String, &FakeApp)) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let guard = rt.enter();
        let (runtime, mut input) =
            TerminalRuntime::test_with_channel_capacity(60, VIEW as u16 + 3, 64);
        let mut app = FakeApp::new(lines, &runtime);
        app.offset = offset.min(app.max_offset());
        app.draw(&runtime);
        let response = run(&mut app, &runtime, &mut input);
        check(response, &app);
        drop(runtime);
        drop(guard);
        rt.shutdown_timeout(Duration::from_millis(100));
    }

    fn assert_ok(response: &str) {
        let parsed: SuccessResponse =
            serde_json::from_str(response).unwrap_or_else(|_| panic!("{response}"));
        assert!(matches!(parsed.result, ResponseResult::Ok {}));
    }

    #[test]
    fn a_long_last_answer_ends_with_its_first_line_under_the_pinned_prompt() {
        with_app(transcript(60), 0, |response, app| {
            assert_ok(&response);
            assert_eq!(app.row(1), "* the last answer starts");
            // No wheel notch followed another closer than the gap.
            let wheels: Vec<Instant> = app
                .sent
                .iter()
                .filter(|(intent, _)| matches!(intent, Intent::WheelUp | Intent::WheelDown))
                .map(|(_, at)| *at)
                .collect();
            assert!(wheels.windows(2).all(|pair| pair[1] - pair[0] >= WHEEL_GAP));
        });
    }

    #[test]
    fn started_from_an_older_turn_it_still_reaches_the_last_answer() {
        with_app(transcript(60), usize::MAX, |response, app| {
            assert_ok(&response);
            assert_eq!(app.row(1), "* the last answer starts");
        });
    }

    #[test]
    fn a_last_turn_that_fits_stays_at_the_bottom() {
        with_app(transcript(2), 0, |response, app| {
            assert_ok(&response);
            assert_eq!(app.offset, 0);
        });
    }

    #[test]
    fn no_prompt_returns_to_the_bottom_with_answer_not_found() {
        let lines = (0..80).map(|index| format!("  text {index}")).collect();
        with_app(lines, 5, |response, app| {
            assert!(response.contains("answer_not_found"), "{response}");
            assert_eq!(app.offset, 0);
        });
    }

    #[test]
    fn leaving_the_alternate_screen_interrupts_it() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let guard = rt.enter();
        let (runtime, _input) =
            TerminalRuntime::test_with_channel_capacity(60, VIEW as u16 + 3, 64);
        let _app = FakeApp::new(transcript(60), &runtime);
        let (respond_to, response_rx) = mpsc::channel();
        let now = Instant::now();
        let Ok(pending) = PendingAnswerScroll::start(
            TerminalId::alloc(),
            "req".into(),
            respond_to,
            test_anchor(),
            &runtime,
            now,
        ) else {
            panic!("the scroll did not start");
        };
        runtime.test_process_pty_bytes(b"\x1b[?1049l");
        assert!(pending.poll(Some(&runtime), now + STEP_TIMEOUT).is_none());
        let response = response_rx
            .recv_timeout(Duration::from_millis(50))
            .expect("a response");
        assert!(response.contains("interrupted"), "{response}");
        drop(runtime);
        drop(guard);
        rt.shutdown_timeout(Duration::from_millis(100));
    }
}
