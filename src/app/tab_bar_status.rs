use std::{
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use tokio::io::AsyncReadExt;

use super::tab_bar_stats::TabBarStatsRuntime;
use super::{
    state::{TabBarChipLook, TabBarSegmentStyle, TabBarStatusSegment},
    App,
};
use crate::config::TabBarRightEntryConfig;

const DATETIME_REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const MAX_COMMAND_LINE_BYTES: usize = 4096;
const MAX_STATUS_TEXT_CHARS: usize = 80;

pub(super) struct TabBarDatetimeRuntime {
    segment_index: usize,
    format: time::format_description::OwnedFormatItem,
}

pub(super) struct TabBarCommandRuntime {
    segment_index: usize,
    command: String,
    interval: Duration,
    timeout: Duration,
    next_run_at: std::time::Instant,
    task: Option<StatusCommandTask>,
}

impl Drop for TabBarCommandRuntime {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort_handle.abort();
            // Kill the process group on the reconfiguring thread instead of waiting
            // for Tokio to schedule cancellation of the command task.
            task.control.terminate();
        }
    }
}

impl App {
    pub(super) fn configure_tab_bar_look(&mut self, config: &crate::config::Config) {
        self.state.tab_bar_chip = match config.tab_bar_right_look() {
            crate::config::TabBarRightLook::Pill => None,
            crate::config::TabBarRightLook::Chip => {
                let (value_bg, value_fg) = config.tab_bar_right_value_colours();
                Some(TabBarChipLook { value_bg, value_fg })
            }
        };
    }

    pub(super) fn configure_tab_bar_status(
        &mut self,
        entries: &[TabBarRightEntryConfig],
        separator: &str,
    ) {
        self.configure_tab_bar_status_on_host(
            entries,
            separator,
            crate::platform::hostname().as_deref(),
        );
    }

    /// [`Self::configure_tab_bar_status`] for a given host name, so the
    /// `hosts` match is testable (fork issue 508).
    pub(super) fn configure_tab_bar_status_on_host(
        &mut self,
        entries: &[TabBarRightEntryConfig],
        separator: &str,
        host: Option<&str>,
    ) {
        self.tab_bar_status_generation = self.tab_bar_status_generation.wrapping_add(1);
        self.tab_bar_datetimes.clear();
        self.tab_bar_commands.clear();
        self.tab_bar_stats = TabBarStatsRuntime::default();
        self.state.tab_bar_right.clear();
        self.state.tab_bar_right_styles.clear();
        self.state.tab_bar_right_separator = sanitize_separator(separator);

        let now = std::time::Instant::now();
        for entry in entries
            .iter()
            .take(crate::config::MAX_TAB_BAR_RIGHT_ENTRIES)
        {
            // A bad colour hides the entry, like the other bad values; the
            // diagnostics name it.
            let host_style = match entry {
                TabBarRightEntryConfig::Hostname { hosts, .. } => {
                    host.and_then(|host| crate::config::host_style_for(hosts, host))
                }
                _ => None,
            };
            let style = match entry.style() {
                Some(style) if entry_colours_valid(style) => {
                    segment_style(style, host_style, entry.kind_name())
                }
                // Reported by `tab_bar_right_diagnostics`; shows nothing.
                _ => continue,
            };
            let segment_index = self.state.tab_bar_right.len();
            match entry {
                TabBarRightEntryConfig::Zoom { .. } => {
                    self.state.tab_bar_right.push(TabBarStatusSegment::Zoom);
                }
                TabBarRightEntryConfig::Notification { .. } => {
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Notification);
                }
                TabBarRightEntryConfig::Invalid { .. } => continue,
                TabBarRightEntryConfig::Hostname { .. } => {
                    let shown = host_style
                        .and_then(|host_style| host_style.alias.as_deref())
                        .unwrap_or_else(|| host.unwrap_or_default());
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Text(sanitize_status_text(shown)));
                }
                TabBarRightEntryConfig::Datetime { format, .. } => {
                    let Ok(format) = crate::config::parse_tab_bar_datetime_format(format) else {
                        continue;
                    };
                    let value = format_local_datetime(&format);
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Text(value));
                    self.tab_bar_datetimes.push(TabBarDatetimeRuntime {
                        segment_index,
                        format,
                    });
                }
                TabBarRightEntryConfig::Text { text, .. } => {
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Text(sanitize_literal_text(text)));
                }
                TabBarRightEntryConfig::Command {
                    command,
                    interval_seconds,
                    timeout_seconds,
                    ..
                } => {
                    if !crate::platform::status_commands_supported()
                        || command.trim().is_empty()
                        || *interval_seconds == 0
                        || *interval_seconds > crate::config::MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS
                        || *timeout_seconds == 0
                        || *timeout_seconds > crate::config::MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS
                    {
                        continue;
                    }
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Text(None));
                    self.tab_bar_commands.push(TabBarCommandRuntime {
                        segment_index,
                        command: command.clone(),
                        interval: Duration::from_secs(*interval_seconds),
                        timeout: Duration::from_secs(*timeout_seconds),
                        next_run_at: now,
                        task: None,
                    });
                }
                TabBarRightEntryConfig::Load { .. }
                | TabBarRightEntryConfig::Uptime { .. }
                | TabBarRightEntryConfig::Memory { .. }
                | TabBarRightEntryConfig::Cpu { .. } => {
                    if !TabBarStatsRuntime::serves(entry) {
                        continue;
                    }
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Text(None));
                    self.tab_bar_stats.register(entry, segment_index);
                }
            }
            self.state.tab_bar_right_styles.push(style);
        }

        // A view shows the far machine's values, so it never reads its own.
        if !self.is_view() {
            self.tab_bar_stats.start(now, &mut self.state.tab_bar_right);
        }

        self.next_tab_bar_datetime_refresh =
            (!self.tab_bar_datetimes.is_empty()).then_some(now + DATETIME_REFRESH_INTERVAL);
    }

    pub(crate) fn handle_tab_bar_status_tasks(&mut self, now: std::time::Instant) -> bool {
        let mut changed = false;

        if self
            .next_tab_bar_datetime_refresh
            .is_some_and(|deadline| now >= deadline)
        {
            for runtime in &self.tab_bar_datetimes {
                let value = format_local_datetime(&runtime.format);
                if let Some(TabBarStatusSegment::Text(current)) =
                    self.state.tab_bar_right.get_mut(runtime.segment_index)
                {
                    changed |= *current != value;
                    *current = value;
                }
            }
            self.next_tab_bar_datetime_refresh = Some(now + DATETIME_REFRESH_INTERVAL);
        }

        if !self.is_view() {
            changed |= self.tab_bar_stats.tick(now, &mut self.state.tab_bar_right);
        }

        // A view's folders are the far Mac's: a status command would run
        // here with one as its cwd and `HERDR_ACTIVE_PANE_CWD` (review M1).
        if self.is_view() {
            return changed;
        }
        let command_due = self
            .tab_bar_commands
            .iter()
            .any(|runtime| runtime.task.is_none() && now >= runtime.next_run_at);
        if !command_due {
            return changed;
        }

        let generation = self.tab_bar_status_generation;
        let (environment, cwd) = self.custom_command_env();
        for runtime in &mut self.tab_bar_commands {
            if runtime.task.is_some() || now < runtime.next_run_at {
                continue;
            }
            runtime.next_run_at = now.checked_add(runtime.interval).unwrap_or(now);
            runtime.task = Some(spawn_status_command(
                self.event_tx.clone(),
                generation,
                runtime.segment_index,
                runtime.command.clone(),
                runtime.timeout,
                environment.clone(),
                cwd.clone(),
            ));
        }

        changed
    }

    pub(crate) fn next_tab_bar_status_deadline(&self) -> Option<std::time::Instant> {
        let view = self.is_view();
        self.tab_bar_commands
            .iter()
            .filter(|runtime| !view && runtime.task.is_none())
            .map(|runtime| runtime.next_run_at)
            .chain(self.next_tab_bar_datetime_refresh)
            .chain(self.tab_bar_stats.next_deadline().filter(|_| !view))
            .min()
    }

    pub(super) fn handle_tab_bar_command_finished(
        &mut self,
        generation: u64,
        segment_index: usize,
        result: Result<Option<String>, String>,
    ) -> bool {
        if generation != self.tab_bar_status_generation {
            return false;
        }
        let Some(runtime) = self
            .tab_bar_commands
            .iter_mut()
            .find(|runtime| runtime.segment_index == segment_index)
        else {
            return false;
        };
        runtime.task = None;

        let output = match result {
            Ok(output) => output,
            Err(error) => {
                tracing::warn!(command = %runtime.command, error, "tab bar status command failed");
                None
            }
        };
        let Some(TabBarStatusSegment::Text(current)) =
            self.state.tab_bar_right.get_mut(segment_index)
        else {
            return false;
        };
        let changed = *current != output;
        *current = output;
        changed
    }
}

fn entry_colours_valid(style: &crate::config::TabBarEntryStyle) -> bool {
    [&style.fg, &style.bg, &style.value_fg]
        .into_iter()
        .flatten()
        .all(|value| crate::config::try_parse_color(value).is_some())
}

/// The entry's look, with what a matching `hosts` entry overrides.
fn segment_style(
    style: &crate::config::TabBarEntryStyle,
    host: Option<&crate::config::TabBarHostStyle>,
    kind: &'static str,
) -> TabBarSegmentStyle {
    let pick = |own: &Option<String>, over: Option<&Option<String>>| {
        over.and_then(Clone::clone).or_else(|| own.clone())
    };
    TabBarSegmentStyle {
        icon: pick(&style.icon, host.map(|host| &host.icon))
            .as_deref()
            .and_then(sanitize_literal_text),
        fg: pick(&style.fg, host.map(|host| &host.fg)),
        bg: pick(&style.bg, host.map(|host| &host.bg)),
        italic: style.italic.unwrap_or(false),
        value_fg: pick(&style.value_fg, host.map(|host| &host.value_fg)),
        kind,
    }
}

fn format_local_datetime(format: &time::format_description::OwnedFormatItem) -> Option<String> {
    let datetime = crate::platform::local_datetime()?;
    datetime
        .format(format)
        .ok()
        .and_then(|value| sanitize_status_text(&value))
}

fn sanitize_separator(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .collect()
}

fn sanitize_literal_text(value: &str) -> Option<String> {
    let value: String = value
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    (!value.is_empty()).then_some(value)
}

fn sanitize_status_text(value: &str) -> Option<String> {
    let value: String = value
        .trim()
        .chars()
        .filter(|character| !character.is_control() && !is_unicode_format_control(*character))
        .take(MAX_STATUS_TEXT_CHARS)
        .collect();
    (!value.is_empty()).then_some(value)
}

fn is_unicode_format_control(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061c}'
            | '\u{06dd}'
            | '\u{070f}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08e2}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

fn command_output_text(output: &[u8]) -> Option<String> {
    let output = String::from_utf8_lossy(output);
    let output = strip_terminal_control_sequences(output.as_bytes());
    let output = String::from_utf8_lossy(&output);
    output.lines().next_back().and_then(sanitize_status_text)
}

#[derive(Clone, Copy)]
enum ControlSequenceState {
    Text,
    Escape,
    EscapeIntermediate,
    Csi,
    Osc,
    StString,
}

fn strip_terminal_control_sequences(value: &[u8]) -> Vec<u8> {
    use ControlSequenceState::*;

    let mut output = Vec::with_capacity(value.len());
    let mut state = Text;
    for &byte in value {
        state = match (state, byte) {
            (Text, b'\x1b') => Escape,
            (Text, _) => {
                output.push(byte);
                Text
            }
            (Escape, b'[') => Csi,
            (Escape, b']') => Osc,
            (Escape, b'P' | b'X' | b'^' | b'_') => StString,
            (Escape, 0x20..=0x2f) => EscapeIntermediate,
            (Escape, 0x30..=0x7e) => Text,
            (Escape, b'\x1b') => Escape,
            (Escape, b'\x18' | b'\x1a') => Text,
            (Escape, byte) if byte.is_ascii_control() => Escape,
            (Escape, _) => {
                output.push(byte);
                Text
            }
            (EscapeIntermediate, 0x20..=0x2f) => EscapeIntermediate,
            (EscapeIntermediate, 0x30..=0x7e) => Text,
            (EscapeIntermediate, b'\x1b') => Escape,
            (EscapeIntermediate, b'\x18' | b'\x1a') => Text,
            (EscapeIntermediate, byte) if byte.is_ascii_control() => EscapeIntermediate,
            (EscapeIntermediate, _) => {
                output.push(byte);
                Text
            }
            (Csi, 0x20..=0x3f) => Csi,
            (Csi, 0x40..=0x7e) => Text,
            (Csi, b'\x1b') => Escape,
            (Csi, b'\x18' | b'\x1a') => Text,
            (Csi, byte) if byte.is_ascii_control() => Csi,
            (Csi, _) => {
                output.push(byte);
                Text
            }
            (Osc, b'\x07') => Text,
            (Osc, b'\x1b') => Escape,
            (Osc, b'\x18' | b'\x1a') => Text,
            (Osc, _) => Osc,
            (StString, b'\x1b') => Escape,
            (StString, b'\x18' | b'\x1a') => Text,
            (StString, _) => StString,
        };
    }
    output
}

async fn read_last_output_line(
    mut stdout: tokio::process::ChildStdout,
) -> std::io::Result<Vec<u8>> {
    let mut current_line = Vec::new();
    let mut last_line = Vec::new();
    let mut ended_with_newline = false;
    let mut buffer = [0_u8; 1024];

    loop {
        let count = stdout.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        for &byte in &buffer[..count] {
            if byte == b'\n' {
                last_line = std::mem::take(&mut current_line);
                ended_with_newline = true;
            } else {
                if current_line.len() < MAX_COMMAND_LINE_BYTES {
                    current_line.push(byte);
                }
                ended_with_newline = false;
            }
        }
    }

    Ok(if ended_with_newline {
        last_line
    } else {
        current_line
    })
}

struct StatusCommandTask {
    abort_handle: tokio::task::AbortHandle,
    control: Arc<StatusCommandControl>,
}

struct StatusCommandControl {
    terminated: AtomicBool,
    process_group: Mutex<Option<crate::platform::StatusCommandGuard>>,
}

impl StatusCommandControl {
    fn is_terminated(&self) -> bool {
        self.terminated.load(Ordering::Acquire)
    }

    fn terminate(&self) {
        self.terminated.store(true, Ordering::Release);
        if let Some(mut process_group) = self
            .process_group
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            process_group.terminate();
        }
    }

    fn register(&self, mut process_group: crate::platform::StatusCommandGuard) {
        let mut registered = self
            .process_group
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.is_terminated() {
            process_group.terminate();
        } else {
            *registered = Some(process_group);
        }
    }
}

fn spawn_status_command(
    event_tx: tokio::sync::mpsc::Sender<crate::events::AppEvent>,
    generation: u64,
    segment_index: usize,
    command: String,
    timeout: Duration,
    environment: Vec<(String, String)>,
    cwd: Option<std::path::PathBuf>,
) -> StatusCommandTask {
    let control = Arc::new(StatusCommandControl {
        terminated: AtomicBool::new(false),
        process_group: Mutex::new(None),
    });
    let task_control = Arc::clone(&control);
    let deadline = tokio::time::Instant::now() + timeout;
    let task = tokio::spawn(async move {
        let result = run_status_command(
            task_control.as_ref(),
            command,
            timeout,
            deadline,
            environment,
            cwd,
        )
        .await;
        task_control.terminate();
        let _ = event_tx
            .send(crate::events::AppEvent::TabBarCommandFinished {
                generation,
                segment_index,
                result,
            })
            .await;
    });
    StatusCommandTask {
        abort_handle: task.abort_handle(),
        control,
    }
}

async fn run_status_command(
    control: &StatusCommandControl,
    command: String,
    timeout: Duration,
    deadline: tokio::time::Instant,
    environment: Vec<(String, String)>,
    cwd: Option<std::path::PathBuf>,
) -> Result<Option<String>, String> {
    if control.is_terminated() || tokio::time::Instant::now() >= deadline {
        return Err(format!("timed out after {}s", timeout.as_secs()));
    }

    let mut process = crate::platform::detached_custom_command_process(&command);
    process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .envs(environment);
    if let Some(cwd) = cwd {
        process.current_dir(cwd);
    }
    crate::platform::configure_status_command(&mut process);

    let mut process = tokio::process::Command::from(process);
    process.kill_on_drop(true);
    let mut child = process.spawn().map_err(|error| error.to_string())?;
    let process_group =
        crate::platform::StatusCommandGuard::new(&child).map_err(|error| error.to_string())?;
    control.register(process_group);
    if control.is_terminated() {
        return Err("status command was cancelled".into());
    }

    let operation = async {
        let stdout = child.stdout.take();
        let read_output = async {
            let Some(stdout) = stdout else {
                return std::io::Result::Ok(Vec::new());
            };
            read_last_output_line(stdout).await
        };
        let (status, output) = tokio::join!(child.wait(), read_output);
        let status = status.map_err(|error| error.to_string())?;
        let output = output.map_err(|error| error.to_string())?;
        if status.success() {
            Ok(command_output_text(&output))
        } else {
            Err(format!("exited with {status}"))
        }
    };
    match tokio::time::timeout_at(deadline, operation).await {
        Ok(result) => result,
        Err(_) => Err(format!("timed out after {}s", timeout.as_secs())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, events::AppEvent};

    fn test_app() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        )
    }

    #[cfg(unix)]
    const MULTILINE_COMMAND: &str = "printf 'old\\nfinal\\n'";
    #[cfg(windows)]
    const MULTILINE_COMMAND: &str = "echo old & echo final";

    #[cfg(unix)]
    const OVER_CAP_COMMAND: &str = "head -c 5000 /dev/zero | tr '\\0' x; printf '\\nREADY\\n'";

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn unique_temp_path(name: &str) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        std::path::PathBuf::from("/var/tmp").join(format!(
            "herdr-tab-status-{name}-{}-{stamp}",
            std::process::id()
        ))
    }

    #[tokio::test]
    async fn status_command_reports_its_sanitized_last_line() {
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(1);
        spawn_status_command(
            event_tx,
            7,
            3,
            MULTILINE_COMMAND.into(),
            Duration::from_secs(2),
            Vec::new(),
            None,
        );

        let event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
            .await
            .expect("status command timed out")
            .expect("status command event channel closed");
        assert!(matches!(
            event,
            AppEvent::TabBarCommandFinished {
                generation: 7,
                segment_index: 3,
                result: Ok(Some(ref output)),
            } if output == "final"
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test(flavor = "current_thread")]
    async fn status_command_timeout_starts_before_task_is_polled() {
        let ran = unique_temp_path("ran-after-timeout");
        let command = format!("printf ran > {}", ran.display());
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(1);
        spawn_status_command(
            event_tx,
            7,
            3,
            command,
            Duration::from_secs(1),
            Vec::new(),
            None,
        );

        std::thread::sleep(Duration::from_millis(1100));
        let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .expect("status command timed out")
            .expect("status command event channel closed");
        let command_ran = ran.exists();
        let _ = std::fs::remove_file(ran);
        assert!(matches!(
            event,
            AppEvent::TabBarCommandFinished {
                result: Err(ref error),
                ..
            } if error == "timed out after 1s"
        ));
        assert!(!command_ran, "status command ran after its deadline");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn status_command_drains_large_output_and_keeps_the_last_line() {
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(1);
        spawn_status_command(
            event_tx,
            7,
            3,
            OVER_CAP_COMMAND.into(),
            Duration::from_secs(30),
            Vec::new(),
            None,
        );

        let event = tokio::time::timeout(Duration::from_secs(40), event_rx.recv())
            .await
            .expect("status command timed out")
            .expect("status command event channel closed");
        assert!(matches!(
            event,
            AppEvent::TabBarCommandFinished {
                result: Ok(Some(ref output)),
                ..
            } if output == "READY"
        ));
    }

    #[test]
    fn stale_command_result_does_not_replace_reloaded_status() {
        let mut app = test_app();
        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Command {
                command: MULTILINE_COMMAND.into(),
                interval_seconds: 5,
                timeout_seconds: 2,
                style: Default::default(),
            }],
            " ",
        );
        let stale_generation = app.tab_bar_status_generation;
        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Text {
                text: "fresh".into(),
                style: Default::default(),
            }],
            " ",
        );

        app.handle_tab_bar_command_finished(stale_generation, 0, Ok(Some("stale".into())));

        assert_eq!(
            app.state.tab_bar_right,
            vec![TabBarStatusSegment::Text(Some("fresh".into()))]
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test(flavor = "current_thread")]
    async fn reload_aborts_an_in_flight_command_task_and_its_descendants() {
        let descendant_started = unique_temp_path("descendant-started");
        let survived = unique_temp_path("survived");
        let command = format!(
            "(printf descendant-started > {}; sleep 1; printf survived > {}) & wait",
            descendant_started.display(),
            survived.display()
        );
        let mut app = test_app();
        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Command {
                command,
                interval_seconds: 5,
                timeout_seconds: 60,
                style: Default::default(),
            }],
            " ",
        );
        app.handle_tab_bar_status_tasks(std::time::Instant::now());
        for _ in 0..2000 {
            if descendant_started.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            descendant_started.exists(),
            "status command descendant did not start"
        );

        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Text {
                text: "reloaded".into(),
                style: Default::default(),
            }],
            " ",
        );

        // Task cancellation is delivered when Tokio next polls the task. Block
        // this current-thread test runtime long enough for the descendant to
        // run, proving config reload kills its process group synchronously.
        std::thread::sleep(Duration::from_millis(1200));
        let descendant_survived = survived.exists();
        let _ = std::fs::remove_file(&descendant_started);
        let _ = std::fs::remove_file(&survived);
        assert!(!descendant_survived, "status command descendant survived");

        assert!(
            tokio::time::timeout(Duration::from_millis(100), app.event_rx.recv())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn in_flight_command_has_no_second_deadline() {
        let mut app = test_app();
        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Command {
                command: MULTILINE_COMMAND.into(),
                interval_seconds: 5,
                timeout_seconds: 2,
                style: Default::default(),
            }],
            " ",
        );

        let now = std::time::Instant::now();
        assert!(app.next_tab_bar_status_deadline().is_some());
        app.handle_tab_bar_status_tasks(now);

        assert!(app.tab_bar_commands[0].task.is_some());
        assert_eq!(app.next_tab_bar_status_deadline(), None);
    }

    #[test]
    fn datetime_refresh_updates_its_segment_once_per_deadline() {
        let mut app = test_app();
        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Datetime {
                format: "%Y-%m-%d %H:%M:%S".into(),
                style: Default::default(),
            }],
            " ",
        );
        app.state.tab_bar_right[0] = TabBarStatusSegment::Text(None);
        let deadline = app
            .next_tab_bar_datetime_refresh
            .expect("datetime refresh deadline");

        assert!(app.handle_tab_bar_status_tasks(deadline));
        assert!(matches!(
            &app.state.tab_bar_right[0],
            TabBarStatusSegment::Text(Some(value)) if !value.is_empty()
        ));
        assert!(!app.handle_tab_bar_status_tasks(deadline));
    }

    #[test]
    fn command_output_uses_sanitized_last_line() {
        assert_eq!(
            command_output_text(b"old\n win\x1b[31mter\r\n"),
            Some("winter".into())
        );
        assert_eq!(command_output_text(b"\r\n"), None);
    }

    #[test]
    fn command_output_strips_ansi_style_sequences() {
        assert_eq!(
            command_output_text(b"\x1b[32mHELLO\x1b[0m"),
            Some("HELLO".into())
        );
    }

    #[test]
    fn command_output_strips_terminal_control_sequence_families() {
        assert_eq!(
            command_output_text(b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\"),
            Some("link".into())
        );
        assert_eq!(
            command_output_text(b"\x1bPignored\x1b\\visible\x1b7"),
            Some("visible".into())
        );
        assert_eq!(command_output_text(b"\x1b[31m\x1b[0m"), None);
        assert_eq!(
            command_output_text(b"\x1b\x07[32mHELLO\x1b[0m"),
            Some("HELLO".into())
        );
        assert_eq!(
            command_output_text(b"\x1bPignored\x18VISIBLE"),
            Some("VISIBLE".into())
        );
        assert_eq!(
            command_output_text(b"\x1bPignored\x1b7VISIBLE"),
            Some("VISIBLE".into())
        );
        assert_eq!(
            command_output_text(b"\x1b]ignored\x1aVISIBLE"),
            Some("VISIBLE".into())
        );
        assert_eq!(command_output_text(b"\xc2\x1b[31m\xa2"), Some("��".into()));

        let styled = format!("\x1b[38;2;1;2;3m{}\x1b[0m", "x".repeat(80));
        assert_eq!(command_output_text(styled.as_bytes()), Some("x".repeat(80)));
    }

    fn hostname_entry(hosts: &str) -> Vec<TabBarRightEntryConfig> {
        #[derive(serde::Deserialize)]
        struct Wrapper {
            entries: Vec<TabBarRightEntryConfig>,
        }
        // An inline table sits on one line.
        let hosts = hosts.replace('\n', " ");
        toml::from_str::<Wrapper>(&format!(
            "entries = [{{ type = \"hostname\", icon = \"H\", bg = \"#111111\", hosts = {{ {hosts} }} }}]"
        ))
        .expect("parse hostname entry")
        .entries
    }

    fn host_segment(
        entries: &[TabBarRightEntryConfig],
        host: Option<&str>,
    ) -> (String, TabBarSegmentStyle) {
        let mut app = test_app();
        app.configure_tab_bar_status_on_host(entries, " ", host);
        let TabBarStatusSegment::Text(Some(text)) = app.state.tab_bar_right[0].clone() else {
            panic!("hostname segment has text");
        };
        (text, app.state.tab_bar_right_styles[0].clone())
    }

    #[test]
    fn hosts_match_exactly_ignoring_case_and_local_and_override_the_entry_look() {
        let entries = hostname_entry(
            r##""host-a.local" = { alias = "host-a", bg = "#d78700", icon = "M" },
               "HOST-B" = { alias = "host-b", fg = "#000000", value_fg = "#cccccc" }"##,
        );
        // With or without .local, either case, on either side.
        for host in ["host-a.local", "host-a", "HOST-A.LOCAL", "host-a."] {
            let (text, style) = host_segment(&entries, Some(host));
            assert_eq!(text, "host-a", "{host}");
            assert_eq!(style.bg.as_deref(), Some("#d78700"), "override bg: {host}");
            assert_eq!(style.icon.as_deref(), Some("M"));
        }
        let (text, style) = host_segment(&entries, Some("host-b.local"));
        assert_eq!(text, "host-b");
        // Overrides only what the host sets; the entry's own look stays.
        assert_eq!(style.bg.as_deref(), Some("#111111"));
        assert_eq!(style.icon.as_deref(), Some("H"));
        assert_eq!(style.fg.as_deref(), Some("#000000"));
        assert_eq!(style.value_fg.as_deref(), Some("#cccccc"));
        // No match is the plain entry; matching is exact, not a prefix.
        for host in ["host-a-2.local", "xhost-a", "host-b"] {
            let (text, style) = host_segment(&entries, Some(host));
            assert_eq!(text, host);
            assert_eq!(style.bg.as_deref(), Some("#111111"));
            assert_eq!(style.icon.as_deref(), Some("H"));
        }
    }

    #[test]
    fn a_bad_host_key_is_dropped_and_reported_and_the_others_apply() {
        let entries = hostname_entry(
            r##""a" = { alias = "good" },
               "b" = { bg = "not-a-colour" },
               "c" = { wobble = 1, alias = "kept" },
               "d" = "text",
               "e" = { alias = "" },
               "f" = { alias = 3 }"##,
        );
        let diagnostics = crate::config::tab_bar_right_diagnostics(&entries);
        assert_eq!(diagnostics.len(), 5, "{diagnostics:#?}");
        let joined = diagnostics.join("\n");
        assert!(joined.contains("hosts.b bg `not-a-colour` is not a colour; ignoring key"));
        assert!(joined.contains("hosts.c has an unknown key `wobble`"));
        assert!(joined.contains("hosts.d is not a table"));
        assert!(joined.contains("hosts.e alias is empty"));
        assert!(joined.contains("hosts.f has a wrong value type for `alias`"));
        assert!(diagnostics
            .iter()
            .all(|d| d.starts_with("ui.tab_bar_right[0] ")));
        assert_eq!(host_segment(&entries, Some("a")).0, "good");
        // The unknown key is skipped, the rest of that host stays.
        assert_eq!(host_segment(&entries, Some("c")).0, "kept");
        // A dropped key does not touch the entry: the plain host name shows.
        for host in ["b", "d", "e", "f"] {
            let (text, style) = host_segment(&entries, Some(host));
            assert_eq!(text, host);
            assert_eq!(style.bg.as_deref(), Some("#111111"));
        }
    }

    #[test]
    fn the_chip_look_is_read_from_the_config() {
        let mut app = test_app();
        assert!(app.state.tab_bar_chip.is_none());
        let config: Config = toml::from_str(
            "[ui]\ntab_bar_right_look = \"chip\"\ntab_bar_right_value_bg = \"#101010\"\ntab_bar_right_value_fg = \"nonsense\"",
        )
        .unwrap();
        app.configure_tab_bar_look(&config);
        let chip = app.state.tab_bar_chip.clone().expect("chip look");
        assert_eq!(chip.value_bg, "#101010");
        assert_eq!(
            chip.value_fg, "#abb2bf",
            "an unreadable colour uses the default"
        );
        app.configure_tab_bar_look(&Config::default());
        assert!(app.state.tab_bar_chip.is_none());
    }

    #[test]
    fn status_text_strips_bidi_and_zero_width_format_controls() {
        assert_eq!(
            sanitize_status_text("safe\u{202e}evil\u{200b}"),
            Some("safeevil".into())
        );
    }

    #[test]
    fn separator_preserves_printable_spacing_and_drops_controls() {
        assert_eq!(sanitize_separator(" \x1b|\n "), " | ");
    }

    // M1 (core-phase5 D6): a view's folders are the far Mac's. A tab-bar
    // status command would run here with one as its cwd and
    // `HERDR_ACTIVE_PANE_CWD`: in a view none runs, and none is due, so the
    // loop does not wake for one.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_view_runs_no_tab_bar_status_command() {
        if !crate::platform::status_commands_supported() {
            return;
        }
        let marker = std::path::PathBuf::from(format!(
            "/var/tmp/herdr-view-status-{}-{}",
            std::process::id(),
            std::time::Instant::now().elapsed().as_nanos()
        ));
        let _ = std::fs::remove_file(&marker);
        let mut app = test_app();
        app.view = Some(crate::app::view_layout::ViewApp::new(
            crate::core_machine::MachineName::parse("loop").unwrap(),
        ));
        let mut far = crate::workspace::Workspace::test_new("far");
        far.identity_cwd = std::env::temp_dir();
        app.state.workspaces.push(far);
        app.state.ensure_test_terminals();
        app.state.active = Some(0);
        app.configure_tab_bar_status(
            &[crate::config::TabBarRightEntryConfig::Command {
                command: format!("printf ran > {}", marker.display()),
                interval_seconds: 1,
                timeout_seconds: 2,
                style: Default::default(),
            }],
            " ",
        );
        assert_eq!(app.next_tab_bar_status_deadline(), None, "none is due");
        app.handle_tab_bar_status_tasks(std::time::Instant::now() + Duration::from_secs(10));
        // Starting a status command records its task in the same call, so the
        // view's own state shows nothing started; no process to wait for.
        assert!(
            app.tab_bar_commands
                .iter()
                .all(|runtime| runtime.task.is_none()),
            "a status command was started in a view"
        );
        // The control: the same call on an app that is not a view starts it.
        let sentinel = std::path::PathBuf::from(format!("{}-sentinel", marker.display()));
        let mut plain = test_app();
        let mut near = crate::workspace::Workspace::test_new("near");
        near.identity_cwd = std::env::temp_dir();
        plain.state.workspaces.push(near);
        plain.state.ensure_test_terminals();
        plain.state.active = Some(0);
        plain.configure_tab_bar_status(
            &[crate::config::TabBarRightEntryConfig::Command {
                command: format!("printf ran > {}", sentinel.display()),
                interval_seconds: 1,
                timeout_seconds: 2,
                style: Default::default(),
            }],
            " ",
        );
        plain.handle_tab_bar_status_tasks(std::time::Instant::now() + Duration::from_secs(10));
        assert!(
            plain
                .tab_bar_commands
                .iter()
                .any(|runtime| runtime.task.is_some()),
            "the same status command starts outside a view"
        );
        assert!(!marker.exists(), "a status command ran in a view");
    }
}
