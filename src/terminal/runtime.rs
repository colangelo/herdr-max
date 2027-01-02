use std::sync::Arc;

use crate::render_signal::RenderSignal;

use bytes::Bytes;
use ratatui::{layout::Rect, Frame};
use tokio::sync::{mpsc, Notify};

use crate::events::AppEvent;
use crate::layout::PaneId;

/// Live runtime for a server-owned terminal.
///
/// The PTY implementation still delegates to the legacy pane runtime while the
/// migration proceeds, but production code now depends on this terminal-layer
/// type instead of the pane module's implementation detail.
pub struct TerminalRuntime(crate::pane::PaneRuntime);

/// Private input ownership token. A respawn preserves TerminalId but replaces
/// this allocation; keeping a weak pointer also prevents allocation reuse.
#[derive(Clone)]
pub(crate) struct TerminalRuntimeInputIdentity(crate::pane::PaneRuntimeInputIdentity);

impl std::fmt::Debug for TerminalRuntimeInputIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalRuntimeInputIdentity")
            .finish_non_exhaustive()
    }
}

impl TerminalRuntime {
    pub(crate) fn input_identity(&self) -> TerminalRuntimeInputIdentity {
        TerminalRuntimeInputIdentity(self.0.input_terminal_identity())
    }

    pub(crate) fn has_input_identity(&self, identity: &TerminalRuntimeInputIdentity) -> bool {
        self.0.has_input_identity(&identity.0)
    }

    /// Stops the runtime and ends its program. `Some` names a herdr-core
    /// program core did not confirm ended (fork issue 347).
    pub fn shutdown(self) -> Option<crate::pane::UnendedCoreProgram> {
        self.0.shutdown()
    }

    /// Labels a core pane's terminal for the pane's public id now (fork
    /// issue 347).
    pub fn relabel_core_pane_id(&self, public_pane_id: &str) {
        self.0.relabel_core_pane_id(public_pane_id);
    }

    pub fn end_program_for_move(&self) -> Result<(), crate::pane::UnconfirmedKill> {
        self.0.end_program_for_move()
    }

    #[cfg(unix)]
    pub fn duplicate_handoff_fd(&self) -> std::io::Result<std::os::fd::RawFd> {
        self.0.duplicate_handoff_fd()
    }

    #[cfg(unix)]
    pub fn preserve_for_handoff(self) {
        self.0.preserve_for_handoff()
    }

    #[cfg(unix)]
    pub fn assume_handoff_ownership(&mut self) {
        self.0.assume_handoff_ownership();
    }

    #[cfg(unix)]
    pub fn set_handoff_reader_paused(&self, paused: bool) {
        self.0.set_handoff_reader_paused(paused);
    }

    #[cfg(unix)]
    pub fn pause_handoff_reader(&self, timeout: std::time::Duration) -> std::io::Result<()> {
        self.0.pause_handoff_reader(timeout)
    }

    #[cfg(unix)]
    pub fn handoff_runtime_state(
        &self,
        pane_id: u32,
    ) -> crate::handoff_runtime::HandoffRuntimeState {
        self.0.handoff_runtime_state(pane_id)
    }

    #[cfg(unix)]
    pub(crate) fn latest_program_status_report(&self) -> Option<crate::pane::ProgramStatusReport> {
        self.0.latest_program_status_report()
    }

    #[cfg(unix)]
    pub fn handoff_history_ansi(&self) -> Option<String> {
        self.0.handoff_history_ansi()
    }

    /// A runtime on a program an earlier server left in herdr-core (D10).
    #[cfg(unix)]
    // Wrapper mirrors pane runtime construction arguments.
    #[allow(clippy::too_many_arguments)]
    pub fn reattach_core(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        link: crate::pane::CoreTerminalLink,
        public_pane_id: Option<String>,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        crate::pane::PaneRuntime::reattach_core(
            pane_id,
            rows,
            cols,
            link,
            public_pane_id,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self)
    }

    /// The program and the agent it runs, for the dead-program check
    /// before a resume (core-phase3 D2).
    pub fn program_identities(
        &self,
    ) -> (
        Option<crate::platform::ProgramIdentity>,
        Option<crate::platform::ProgramIdentity>,
    ) {
        self.0.program_identities()
    }

    /// The herdr-core terminal this runtime shows, if any (D10).
    pub fn core_terminal(&self) -> Option<crate::pane::CoreTerminalLink> {
        self.0.core_terminal()
    }

    /// The run of the core program this pane shows (core-phase5 D7, #316).
    pub(crate) fn core_run(&self) -> Option<crate::pane::CoreProgramRun> {
        self.0.core_run()
    }

    /// Whether core shows the program live now as `check` names it (fork
    /// issue 317 M1).
    pub(crate) fn check_core_run(
        &self,
        check: crate::pane::CoreRunCheck<'_>,
    ) -> Result<(), String> {
        self.0.check_core_run(check)
    }

    /// A guarded close's end of the program, before the pane leaves its
    /// layout (fork issues 317 M1 and 321).
    pub(crate) fn end_checked_core_program(
        &self,
        check: crate::pane::CoreRunCheck<'_>,
    ) -> Result<(), crate::pane::GuardedEndRefusal> {
        self.0.end_checked_core_program(check)
    }

    /// A view server's pane on the far terminal `address` (core-phase5 D6).
    #[cfg(unix)]
    pub(crate) fn view_core(
        pane_id: PaneId,
        address: String,
        scrollback_limit_bytes: usize,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        crate::pane::PaneRuntime::view_core(
            pane_id,
            address,
            scrollback_limit_bytes,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self)
    }

    /// A view server's pane: the far size (rows, cols) its grid keeps.
    #[cfg(unix)]
    pub(crate) fn view_size(&self) -> Option<(u16, u16)> {
        self.0.view_size()
    }

    /// A view server's pane that cannot type.
    #[cfg(unix)]
    pub(crate) fn view_read_only(&self) -> bool {
        self.0.view_read_only()
    }

    /// A view server's pane whose far address holds another terminal now
    /// (security review M3).
    #[cfg(unix)]
    pub(crate) fn view_replaced(&self) -> bool {
        self.0.view_replaced()
    }

    /// The far program a view server's pane is bound to (security review
    /// M3).
    #[cfg(unix)]
    pub(crate) fn view_instance(&self) -> Option<crate::view::instance::FarInstance> {
        self.0.view_instance()
    }

    /// A view server's pane follows the far terminal's new size (D6, R8).
    /// False when the size is over the view's budget (review M4).
    #[cfg(unix)]
    pub(crate) fn follow_view_size(&self, rows: u16, cols: u16) -> bool {
        self.0.follow_view_size(rows, cols)
    }

    /// Core reported typing through another viewer of this core pane
    /// (rex-viewer D7).
    #[cfg(unix)]
    pub(crate) fn note_viewer_input(&self, draft: bool, at_ms: u64, draft_len: Option<u32>) {
        self.0.note_viewer_input(draft, at_ms, draft_len);
    }

    /// Whether a typed send to this pane may go now, given the draft a person
    /// left in it through another viewer (rex-viewer D7). Asked once per
    /// send; `Clear` off the core backend.
    #[cfg(unix)]
    pub(crate) fn viewer_draft(&self) -> crate::pane::ViewerDraft {
        self.0.viewer_draft()
    }

    /// Another viewer sized this core pane's terminal: the grid follows
    /// (rex-viewer D3). False for a view, a PTY pane or an over-budget size.
    #[cfg(unix)]
    pub(crate) fn follow_core_size(&self, rows: u16, cols: u16) -> bool {
        self.0.follow_core_size(rows, cols)
    }

    /// The core machine this runtime's program runs on (core-phase5 D5).
    #[cfg(unix)]
    pub(crate) fn core_machine(&self) -> Option<&crate::core_machine::MachineName> {
        self.0.core_machine()
    }

    /// Whether a core program outlives this runtime (D10).
    pub fn set_keep_core_terminal(&self, keep: bool) {
        self.0.set_keep_core_terminal(keep);
    }

    /// Mirrors herdr's agent status into a core pane (core-status-mirror).
    pub fn mirror_core_status(&self, record: crate::pane::CoreStatusRecord) {
        self.0.mirror_core_status(record);
    }

    #[cfg(unix)]
    pub fn from_handoff_fd(
        import: crate::handoff_runtime::ImportedHandoffRuntime,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        crate::pane::PaneRuntime::from_handoff_fd(
            import,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self)
    }

    // Wrapper mirrors pane runtime construction arguments.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        shell_config: crate::pane::PaneShellConfig<'_>,
        launch_env: &crate::pane::PaneLaunchEnv,
        runtime: crate::pane::RuntimeChoice,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        crate::pane::PaneRuntime::spawn(
            pane_id,
            rows,
            cols,
            cwd,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            shell_config,
            launch_env,
            runtime,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self)
    }

    /// A restored pane's shell with its saved history, on the backend
    /// `runtime` names (core-backend D1; a restored core pane uses
    /// `reattach_core`).
    // Wrapper mirrors pane runtime construction arguments.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_initial_history(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        shell_config: crate::pane::PaneShellConfig<'_>,
        launch_env: &crate::pane::PaneLaunchEnv,
        initial_history_ansi: Option<&str>,
        runtime: crate::pane::RuntimeChoice,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        crate::pane::PaneRuntime::spawn_with_initial_history(
            pane_id,
            rows,
            cols,
            cwd,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            shell_config,
            launch_env,
            initial_history_ansi,
            runtime,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self)
    }

    // Wrapper mirrors pane runtime construction arguments.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_shell_command(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        command: &str,
        launch_env: &crate::pane::PaneLaunchEnv,
        agent_detection: crate::pane::AgentDetection,
        runtime: crate::pane::RuntimeChoice,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        crate::pane::PaneRuntime::spawn_shell_command(
            pane_id,
            rows,
            cols,
            cwd,
            command,
            launch_env,
            agent_detection,
            runtime,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self)
    }

    // Wrapper mirrors pane runtime construction arguments, including detection policy.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_argv_command(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        argv: &[String],
        launch_env: &crate::pane::PaneLaunchEnv,
        agent_detection: crate::pane::AgentDetection,
        runtime: crate::pane::RuntimeChoice,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        crate::pane::PaneRuntime::spawn_argv_command(
            pane_id,
            rows,
            cols,
            cwd,
            argv,
            launch_env,
            agent_detection,
            runtime,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self)
    }

    pub fn apply_host_terminal_theme(&self, theme: crate::terminal_theme::TerminalTheme) {
        self.0.apply_host_terminal_theme(theme);
    }

    pub fn apply_host_terminal_appearance(
        &self,
        appearance: Option<crate::terminal_theme::HostAppearance>,
    ) {
        self.0.apply_host_terminal_appearance(appearance);
    }

    pub fn begin_graceful_release(&self, agent: crate::detect::Agent) {
        self.0.begin_graceful_release(agent);
    }

    pub fn reset_agent_detection(&self) {
        self.0.reset_agent_detection();
    }

    pub fn probe_fast_until(&self, until: std::time::Instant) {
        self.0.probe_fast_until(until);
    }

    #[cfg(test)]
    pub(crate) fn agent_detection_reset_notify_for_test(
        &self,
    ) -> std::sync::Arc<tokio::sync::Notify> {
        self.0.agent_detection_reset_notify_for_test()
    }

    pub(crate) fn sync_detection_authority(&self, terminal: &super::TerminalState) {
        use crate::pane::DetectionAuthority;
        let authority = if terminal.program_status_active() {
            DetectionAuthority::Program
        } else if terminal.full_lifecycle_hook_authority_active() {
            DetectionAuthority::Hook
        } else {
            DetectionAuthority::Process
        };
        self.0
            .set_self_reported_agent_active(terminal.self_reported_agent_active());
        self.0.set_detection_authority(authority);
    }

    pub(crate) fn accept_reported_shell_return(&self, observed_at: std::time::Instant) -> bool {
        self.0.accept_reported_shell_return(observed_at)
    }

    pub fn resize(&self, rows: u16, cols: u16, cell_width_px: u32, cell_height_px: u32) {
        self.0.resize(rows, cols, cell_width_px, cell_height_px);
    }

    #[cfg(unix)]
    pub fn nudge_child_redraw_after_handoff(&self) {
        self.0.nudge_child_redraw_after_handoff();
    }

    #[cfg(unix)]
    pub fn redraw_child(&self) {
        self.0.redraw_child();
    }

    #[cfg(unix)]
    pub fn force_detection_rescan(&self) {
        self.0.force_detection_rescan();
    }

    pub fn scroll_up(&self, lines: usize) {
        self.0.scroll_up(lines);
    }

    pub fn scroll_down(&self, lines: usize) {
        self.0.scroll_down(lines);
    }

    pub fn scroll_reset(&self) {
        self.0.scroll_reset();
    }

    pub fn clear_screen(&self) -> Result<(), String> {
        self.0.clear_screen()
    }

    pub fn clear_scrollback(&self) {
        self.0.clear_scrollback();
    }

    pub fn set_scroll_offset_from_bottom(&self, lines: usize) {
        self.0.set_scroll_offset_from_bottom(lines);
    }

    pub fn scroll_metrics(&self) -> Option<crate::pane::ScrollMetrics> {
        self.0.scroll_metrics()
    }

    pub(crate) fn search_text_window(
        &self,
        query: &str,
        case_sensitive: bool,
        direction: crate::pane::TerminalSearchDirection,
        cursor: crate::pane::TerminalTextPoint,
        previous: Option<(
            crate::pane::TerminalTextPoint,
            crate::pane::TerminalTextPoint,
        )>,
        limit: usize,
    ) -> crate::pane::TerminalSearchWindow {
        self.0
            .search_text_window(query, case_sensitive, direction, cursor, previous, limit)
    }

    pub(crate) fn word_motion_target(
        &self,
        row: u32,
        col: u16,
        motion: crate::pane::TerminalWordMotion,
    ) -> Option<crate::pane::TerminalTextPoint> {
        self.0.word_motion_target(row, col, motion)
    }

    pub(crate) fn terminal_dimensions(&self) -> Option<(u16, u16)> {
        self.0.terminal_dimensions()
    }

    pub(crate) fn paragraph_motion_target(
        &self,
        row: u32,
        direction: i8,
    ) -> Option<crate::pane::TerminalTextPoint> {
        self.0.paragraph_motion_target(row, direction)
    }

    pub fn bracketed_paste_enabled(&self) -> bool {
        self.0.bracketed_paste_enabled()
    }

    pub fn mouse_reporting_enabled(&self) -> bool {
        self.0.mouse_reporting_enabled()
    }

    pub fn sgr_pixel_mouse_enabled(&self) -> bool {
        self.0.sgr_pixel_mouse_enabled()
    }

    pub fn plain_page_keys_use_host_scrollback(&self) -> Option<bool> {
        self.0.plain_page_keys_use_host_scrollback()
    }

    /// Whether the shell's input line is empty, from OSC 133 marks; `None` when unknown.
    pub fn input_line_empty(&self) -> Option<bool> {
        self.0.input_line_empty()
    }

    /// Reads only whether the alternate screen is active.
    pub fn alternate_screen_active(&self) -> bool {
        self.0.alternate_screen_active()
    }

    pub fn cursor_state(
        &self,
        area: Rect,
        show_cursor: bool,
    ) -> Option<crate::pane::TerminalCursorState> {
        self.0.cursor_state(area, show_cursor)
    }

    pub fn synchronized_output_active(&self) -> bool {
        self.0.synchronized_output_active()
    }

    pub(crate) fn synchronized_output_state(&self) -> (bool, u64) {
        self.0.synchronized_output_state()
    }

    pub fn visible_text(&self) -> String {
        self.0.visible_text()
    }

    pub fn visible_ansi(&self) -> String {
        self.0.visible_ansi()
    }

    pub fn detection_text(&self) -> String {
        self.0.detection_text()
    }

    pub(crate) fn detection_text_after(&self, known: Option<u64>) -> Option<(String, Option<u64>)> {
        self.0.detection_text_after(known)
    }

    pub fn detection_ansi(&self) -> String {
        self.0.detection_ansi()
    }

    pub fn terminal_title(&self) -> Option<String> {
        self.0.terminal_title()
    }

    pub fn agent_osc_title(&self) -> String {
        self.0.agent_osc_title()
    }

    pub fn agent_osc_progress(&self) -> String {
        self.0.agent_osc_progress()
    }

    pub fn agent_osc_status(&self) -> String {
        self.0.agent_osc_status()
    }

    pub(crate) fn recent_text_snapshot(&self, lines: usize) -> crate::pane::TerminalReadSnapshot {
        self.0.recent_text_snapshot(lines)
    }

    pub(crate) fn recent_ansi_snapshot(&self, lines: usize) -> crate::pane::TerminalReadSnapshot {
        self.0.recent_ansi_snapshot(lines)
    }

    #[cfg(test)]
    pub fn recent_unwrapped_text(&self, lines: usize) -> String {
        self.0.recent_unwrapped_text_snapshot(lines).text
    }

    pub(crate) fn recent_unwrapped_text_snapshot(
        &self,
        lines: usize,
    ) -> crate::pane::TerminalReadSnapshot {
        self.0.recent_unwrapped_text_snapshot(lines)
    }

    pub(crate) fn recent_unwrapped_ansi_snapshot(
        &self,
        lines: usize,
    ) -> crate::pane::TerminalReadSnapshot {
        self.0.recent_unwrapped_ansi_snapshot(lines)
    }

    pub fn snapshot_history(&self) -> Option<String> {
        self.0.snapshot_history()
    }

    pub fn extract_selection(&self, selection: &crate::selection::Selection) -> Option<String> {
        self.0.extract_selection(selection)
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, show_cursor: bool) {
        self.0.render(frame, area, show_cursor);
    }

    pub(crate) fn collect_dirty_patch_snapshot(
        &self,
        area_width: u16,
        area_height: u16,
    ) -> Option<crate::pane::TerminalDirtyPatchSnapshot> {
        self.0.collect_dirty_patch_snapshot(area_width, area_height)
    }

    pub fn visible_hyperlinks(&self, area: Rect) -> Vec<((u16, u16), String, String)> {
        self.0.visible_hyperlinks(area)
    }

    pub(crate) fn link_regions_at(
        &self,
        col: u16,
        row: u16,
        resolve: fn(&str, usize) -> Option<std::ops::Range<usize>>,
    ) -> Vec<crate::api::schema::PaneLinkRegion> {
        self.0.link_regions_at(col, row, resolve)
    }

    pub(crate) fn link_target_at(&self, col: u16, row: u16) -> Option<crate::ghostty::LinkTarget> {
        self.0.link_target_at(col, row)
    }

    pub fn kitty_image_placements_with_data_filter<F>(
        &self,
        needs_data: F,
    ) -> Vec<crate::ghostty::KittyImagePlacement>
    where
        F: FnMut(crate::ghostty::KittyImageDescriptor) -> bool,
    {
        self.0.kitty_image_placements_with_data_filter(needs_data)
    }

    pub(crate) fn kitty_image_fingerprints(&self, image_ids: &[u32]) -> Vec<Option<u64>> {
        self.0.kitty_image_fingerprints(image_ids)
    }

    pub fn keyboard_protocol(&self) -> crate::input::KeyboardProtocol {
        self.0.keyboard_protocol()
    }

    pub fn modify_other_keys_level(&self) -> u8 {
        self.0.modify_other_keys_level()
    }

    pub fn encode_terminal_key(&self, key: crate::input::TerminalKey) -> Vec<u8> {
        self.0.encode_terminal_key(key)
    }

    pub(crate) fn encode_application_scroll(
        &self,
        intent: crate::api::schema::PaneApplicationScrollIntent,
        count: u16,
    ) -> Option<Vec<u8>> {
        self.0.encode_application_scroll(intent, count)
    }

    pub fn try_send_bytes(&self, bytes: Bytes) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.0.try_send_bytes(bytes)
    }

    pub fn try_send_bytes_from(
        &self,
        bytes: Bytes,
        source: crate::pane::InputSource,
    ) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.0.try_send_bytes_from(bytes, source)
    }

    pub(crate) fn validate_input_submission(&self, bytes: &[u8]) -> std::io::Result<()> {
        self.0.validate_input_submission(bytes)
    }

    pub fn queue_user_input_submission(
        &self,
        text: Bytes,
        enter: Bytes,
        delay: std::time::Duration,
        deadline: Option<std::time::Instant>,
    ) -> std::io::Result<std::sync::mpsc::Receiver<std::io::Result<()>>> {
        self.0
            .queue_user_input_submission(text, enter, delay, deadline)
    }

    #[cfg(test)]
    pub(crate) fn test_verdict_publisher(
        &self,
    ) -> impl Fn(crate::pane::DetectedVerdict) + Send + Sync + 'static {
        self.0.test_verdict_publisher()
    }

    pub(crate) fn detected_verdict_reader(
        &self,
    ) -> impl Fn() -> crate::pane::DetectedVerdict + Send + Sync + 'static {
        self.0.detected_verdict_reader()
    }

    pub(crate) fn queue_paced_input(
        &self,
        writes: Vec<crate::pane::PacedWrite>,
        gate: crate::pty::SubmitGate,
    ) -> crate::pane::PacedInput {
        self.0.queue_paced_input(writes, gate)
    }

    pub fn try_send_paste_from(
        &self,
        text: String,
        source: crate::pane::InputSource,
    ) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.0.try_send_paste_from(text, source)
    }

    pub fn try_send_focus_event(&self, event: crate::ghostty::FocusEvent) -> bool {
        self.0.try_send_focus_event(event)
    }

    pub fn wheel_routing(&self) -> Option<crate::pane::WheelRouting> {
        self.0.wheel_routing()
    }

    pub(crate) fn screen_text_snapshot(
        &self,
    ) -> Option<(
        crate::ghostty::ActiveScreen,
        crate::terminal::ScreenSnapshot,
    )> {
        let (screen, cols, rows) = self.0.screen_text_snapshot()?;
        Some((screen, crate::terminal::ScreenSnapshot { cols, rows }))
    }

    pub(crate) fn screen_text_snapshot_with_seq(
        &self,
    ) -> Option<(
        crate::ghostty::ActiveScreen,
        crate::terminal::ScreenSnapshot,
        u64,
    )> {
        for _ in 0..3 {
            let before = self.content_seq();
            if !before.is_multiple_of(2) {
                continue;
            }
            let (screen, snapshot) = self.screen_text_snapshot()?;
            let after = self.content_seq();
            if before == after {
                return Some((screen, snapshot, after));
            }
        }
        None
    }

    pub fn encode_mouse_button(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        self.0.encode_mouse_button(kind, position, modifiers)
    }

    pub(crate) fn encode_mouse_motion(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        self.0.encode_mouse_motion(kind, position, modifiers)
    }

    pub(crate) fn encode_mouse_wheel(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        self.0.encode_mouse_wheel(kind, position, modifiers)
    }

    pub(crate) fn pixel_size(&self) -> Option<(u32, u32)> {
        self.0.pixel_size()
    }

    pub fn encode_alternate_scroll(
        &self,
        kind: crossterm::event::MouseEventKind,
    ) -> Option<Vec<u8>> {
        self.0.encode_alternate_scroll(kind)
    }

    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        self.0.cwd()
    }

    #[cfg(all(test, unix))]
    pub(crate) fn test_last_seen_in(&self, child: u32, cwd: std::path::PathBuf) {
        self.0.test_last_seen_in(child, cwd);
    }

    /// See [`crate::pane::PaneRuntime::refresh_cwd`].
    pub fn refresh_cwd(&self) {
        self.0.refresh_cwd();
    }

    pub fn cached_cwd(&self) -> Option<std::path::PathBuf> {
        self.0.cached_cwd()
    }

    pub fn cwd_for_persistence(&self) -> Option<std::path::PathBuf> {
        self.0.cwd_for_persistence()
    }

    pub fn follow_cwd(&self) -> Option<std::path::PathBuf> {
        self.0.follow_cwd()
    }

    pub fn foreground_cwd(&self) -> Option<std::path::PathBuf> {
        self.0.foreground_cwd()
    }

    /// Whether this runtime's program has reported its exit.
    pub fn exit_reported(&self) -> bool {
        self.0.exit_reported()
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.0.child_pid()
    }

    pub(crate) fn current_size(&self) -> (u16, u16) {
        self.0.current_size()
    }

    pub(crate) fn content_seq(&self) -> u64 {
        self.0.content_seq()
    }
}

#[cfg(test)]
impl TerminalRuntime {
    #[cfg(unix)]
    pub(crate) fn test_set_agent_program(&self, agent: Option<crate::platform::ProgramIdentity>) {
        self.0.test_set_agent_program(agent);
    }

    #[cfg(unix)]
    pub(crate) fn test_start_basic_detection(&mut self) -> mpsc::Receiver<crate::events::AppEvent> {
        self.0.test_start_basic_detection()
    }

    #[cfg(unix)]
    pub(crate) async fn test_wait_for_detection_reads(&self, expected: usize) {
        self.0.test_wait_for_detection_reads(expected).await;
    }

    pub(crate) fn test_detection_text_reads(&self) -> usize {
        self.0.test_detection_text_reads()
    }

    pub(crate) fn test_scroll_metrics_reads(&self) -> usize {
        self.0.test_scroll_metrics_reads()
    }

    #[cfg(unix)]
    pub(crate) fn test_enable_kitty_source_forwarding(&self) {
        self.0.test_enable_kitty_source_forwarding();
    }

    pub(crate) fn test_contend_during_dirty_collection(
        &self,
        bytes: Vec<u8>,
    ) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<bool>) {
        self.0.test_contend_during_dirty_collection(bytes)
    }

    pub(crate) fn test_with_channel(cols: u16, rows: u16) -> (Self, mpsc::Receiver<Bytes>) {
        let (runtime, rx) = crate::pane::PaneRuntime::test_with_channel(cols, rows);
        (Self(runtime), rx)
    }

    #[cfg(unix)]
    pub(crate) fn test_with_actor(actor: crate::pty::actor::PtyIoActorHandle) -> Self {
        Self(crate::pane::PaneRuntime::test_with_actor(actor))
    }

    pub(crate) fn test_with_channel_capacity(
        cols: u16,
        rows: u16,
        capacity: usize,
    ) -> (Self, mpsc::Receiver<Bytes>) {
        let (runtime, rx) =
            crate::pane::PaneRuntime::test_with_channel_capacity(cols, rows, capacity);
        (Self(runtime), rx)
    }

    pub(crate) fn test_with_screen_bytes(cols: u16, rows: u16, bytes: &[u8]) -> Self {
        Self(crate::pane::PaneRuntime::test_with_screen_bytes(
            cols, rows, bytes,
        ))
    }

    pub(crate) fn test_process_pty_bytes(&self, bytes: &[u8]) -> Vec<Bytes> {
        self.0.test_process_pty_bytes(bytes)
    }

    pub(crate) fn test_with_scrollback_bytes(
        cols: u16,
        rows: u16,
        scrollback_limit_bytes: usize,
        bytes: &[u8],
    ) -> Self {
        Self(crate::pane::PaneRuntime::test_with_scrollback_bytes(
            cols,
            rows,
            scrollback_limit_bytes,
            bytes,
        ))
    }

    pub(crate) fn test_with_channel_and_scrollback_bytes(
        cols: u16,
        rows: u16,
        scrollback_limit_bytes: usize,
        bytes: &[u8],
        channel_capacity: usize,
    ) -> (Self, mpsc::Receiver<Bytes>) {
        let (runtime, rx) = crate::pane::PaneRuntime::test_with_channel_and_scrollback_bytes(
            cols,
            rows,
            scrollback_limit_bytes,
            bytes,
            channel_capacity,
        );
        (Self(runtime), rx)
    }
}
// Restored fork items (v0.9.3 sync): re-home next to their kin later.
impl TerminalRuntime {
    /// `try_send_bytes` for automatic writes that are not pane activity.
    pub fn try_send_bytes_untracked(
        &self,
        bytes: Bytes,
    ) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.0.try_send_bytes_untracked(bytes)
    }

    /// When input from a user or caller last reached the pane, in unix ms.
    pub fn last_input_at_ms(&self) -> Option<i64> {
        self.0.last_input_at_ms()
    }

    /// When a person last typed or pasted into the pane from an attached
    /// client, in unix ms.
    pub fn last_human_input_at_ms(&self) -> Option<i64> {
        self.0.last_human_input_at_ms()
    }

    pub(crate) fn input_activity(&self) -> std::sync::Arc<crate::pane::InputActivity> {
        self.0.input_activity()
    }
}
