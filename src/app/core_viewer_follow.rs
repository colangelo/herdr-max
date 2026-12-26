//! What other viewers of herdr's core terminals do to them
//! (openspec/changes/rex-viewer-over-herdr-core, D3 and D7), as the viewer
//! subscription reports it. Unix only, like the core backend.
//!
//! - Size: core panes follow the size another viewer gave their terminal, so
//!   the grid, and so detection and `pane read`, match what the program draws.
//!   Nothing is sent back to core; herdr sizes the terminal again when its own
//!   rect changes.
//! - Typing: herdr never sees keys typed through another viewer, so the typed
//!   sends of the API (`agent.message`, `agent.prompt`, `pane.send_text`,
//!   `pane.send_input`) wait for the draft core reports, as they would for
//!   one typed in herdr's own TUI.

use super::App;
use crate::pane::{CoreSize, CoreViewerFact, CoreViewerInput};
use crate::terminal::TerminalId;

impl App {
    pub(super) fn handle_core_viewer(&mut self, fact: CoreViewerFact) {
        // A view follows its far terminals through its own watcher, and its
        // panes send nothing.
        if self.view.is_some() {
            return;
        }
        match fact {
            CoreViewerFact::Size(size) => self.follow_core_size(size),
            CoreViewerFact::Input(input) => self.note_core_viewer_input(input),
        }
    }

    fn core_terminal_at(&self, address: &str) -> Option<TerminalId> {
        self.terminal_runtimes
            .iter()
            .map(|(id, _)| id)
            .find(|id| self.primary_core_address(id).as_deref() == Some(address))
            .cloned()
    }

    fn follow_core_size(&mut self, size: CoreSize) {
        let Some(terminal_id) = self.core_terminal_at(&size.address) else {
            return;
        };
        let followed = self
            .terminal_runtimes
            .get(&terminal_id)
            .is_some_and(|runtime| runtime.follow_core_size(size.rows, size.cols));
        if followed {
            if let Some(state) = self.state.terminals.get_mut(&terminal_id) {
                state.revision = state.revision.saturating_add(1);
            }
        }
    }

    fn note_core_viewer_input(&mut self, input: CoreViewerInput) {
        let Some(terminal_id) = self.core_terminal_at(&input.address) else {
            return;
        };
        if let Some(runtime) = self.terminal_runtimes.get(&terminal_id) {
            runtime.note_viewer_input(input.draft, input.at_ms, input.draft_len);
        }
    }

    /// Whether a typed send to this pane may go now (rex-viewer D7, with the user's
    /// rule of 2026-12-03 that stray keys must not stop a send for good).
    /// `Err` carries why it waits: core reports a fresh draft a person left
    /// in the pane through another viewer (a Rex block). A draft nobody has
    /// touched for its window goes the other way: the line is cleared first
    /// (ctrl-u), so the stray text does not join the message, the clearing is
    /// logged, and `Ok` lets the send through. A pane outside herdr-core, and
    /// a core that reports nothing, always `Ok`.
    pub(super) fn viewer_draft_gate(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
    ) -> Result<(), String> {
        let Some(runtime) = self.lookup_runtime_sender(ws_idx, pane_id) else {
            return Ok(());
        };
        match runtime.viewer_draft() {
            crate::pane::ViewerDraft::Clear => Ok(()),
            crate::pane::ViewerDraft::Fresh => Err(
                "a person is typing in this pane through another viewer (herdr-core reports a \
                 fresh unsent draft); nothing was typed. Try again when they have sent it"
                    .to_string(),
            ),
            crate::pane::ViewerDraft::Stale { chars, at_ms } => {
                // ctrl-u: the same key a person would press to clear the line.
                runtime
                    .try_send_bytes(bytes::Bytes::from_static(b"\x15"))
                    .map_err(|err| format!("could not clear a stale draft first: {err}"))?;
                tracing::info!(
                    pane = pane_id.raw(),
                    chars = ?chars,
                    typed_at = %clock_utc(at_ms),
                    "cleared a stale draft typed through another viewer before sending"
                );
                Ok(())
            }
        }
    }
}

/// `HH:MM` UTC of a unix ms time, for the log.
fn clock_utc(unix_ms: u64) -> String {
    let minutes = unix_ms / 60_000;
    format!("{:02}:{:02}Z", minutes / 60 % 24, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{
        Method, PaneSendInputParams, PaneSendKeysParams, PaneSendTextParams, Request,
    };
    use crate::app::api::RespawnTarget;

    /// One workspace whose only pane runs in a fake core, sized as herdr's
    /// layout would size it.
    fn app_with_a_core_pane() -> (App, TerminalId) {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        crate::pane::set_preferred_runtime(true);
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("viewers")];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        app.state.default_shell = "/bin/cat".into();
        let pane = app.state.workspaces[0].tabs[0].root_pane;
        assert!(app.respawn_pane_runtime(pane, RespawnTarget::Shell));
        let terminal_id = app.state.workspaces[0]
            .terminal_id(pane)
            .cloned()
            .expect("terminal");
        let runtime = app.terminal_runtimes.get(&terminal_id).expect("a runtime");
        assert!(runtime.core_terminal().is_some(), "a core pane");
        runtime.resize(24, 80, 8, 16);
        (app, terminal_id)
    }

    fn address_of(app: &App, terminal_id: &TerminalId) -> String {
        app.primary_core_address(terminal_id)
            .expect("a primary address")
    }

    fn finish(mut app: App) {
        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    // Rex viewer D3 (V7): a Rex block running `hc attach` sizes the terminal.
    // herdr's grid follows, so detection and `pane read` see the screen the
    // program draws, and the layout asking for herdr's rect again does not
    // take it back.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_core_pane_grid_follows_the_size_another_viewer_gave_its_terminal() {
        let core = crate::pane::FakeCore::start();
        std::env::set_var("HC_SOCKET", &core.socket);
        let (mut app, terminal_id) = app_with_a_core_pane();
        let address = address_of(&app, &terminal_id);
        let revision = app.state.terminals[&terminal_id].revision;

        app.handle_core_viewer(CoreViewerFact::Size(CoreSize {
            address,
            rows: 30,
            cols: 100,
        }));

        let runtime = app.terminal_runtimes.get(&terminal_id).expect("a runtime");
        assert_eq!(runtime.current_size(), (30, 100));
        runtime.resize(24, 80, 8, 16);
        assert_eq!(runtime.current_size(), (30, 100), "the same rect again");
        assert!(app.state.terminals[&terminal_id].revision > revision);
        runtime.resize(20, 70, 8, 16);
        assert_eq!(runtime.current_size(), (20, 70), "a new rect is herdr's");
        finish(app);
    }

    // Fork issue 513: herdr's own input makes core size the terminal to
    // herdr's size again, and the program repaints for it at once. The grid
    // takes herdr's size before the input goes, so that repaint does not
    // wrap in the other viewer's narrower grid and stay broken after.
    #[tokio::test(flavor = "multi_thread")]
    async fn herdrs_input_takes_its_size_back_before_it_reaches_the_program() {
        let core = crate::pane::FakeCore::start();
        std::env::set_var("HC_SOCKET", &core.socket);
        let (mut app, terminal_id) = app_with_a_core_pane();
        let address = address_of(&app, &terminal_id);
        app.handle_core_viewer(CoreViewerFact::Size(CoreSize {
            address,
            rows: 30,
            cols: 40,
        }));
        let runtime = app.terminal_runtimes.get(&terminal_id).expect("a runtime");
        assert_eq!(
            runtime.current_size(),
            (30, 40),
            "following the other viewer"
        );

        runtime
            .try_send_bytes(bytes::Bytes::from_static(b"x"))
            .expect("the input is queued");

        assert_eq!(runtime.current_size(), (24, 80), "herdr's own size, first");
        runtime.resize(24, 80, 8, 16);
        assert_eq!(runtime.current_size(), (24, 80), "and no follow is left");
        finish(app);
    }

    // Fork issue 522: `pane.redraw` for every pane takes herdr's size back
    // from a small viewer that sized a core pane, and answers how many panes
    // it reached; nothing is typed into the pane.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_redraw_of_every_pane_takes_herdrs_size_back_from_a_small_viewer() {
        let core = crate::pane::FakeCore::start();
        std::env::set_var("HC_SOCKET", &core.socket);
        let (mut app, terminal_id) = app_with_a_core_pane();
        let address = address_of(&app, &terminal_id);
        app.handle_core_viewer(CoreViewerFact::Size(CoreSize {
            address,
            rows: 12,
            cols: 40,
        }));
        let runtime = app.terminal_runtimes.get(&terminal_id).expect("a runtime");
        assert_eq!(runtime.current_size(), (12, 40), "the small viewer's size");

        let response = request(
            &mut app,
            Method::PaneRedraw(crate::api::schema::PaneRedrawParams { pane_id: None }),
        );

        assert_eq!(response["result"]["type"], "pane_redrawn", "{response}");
        assert_eq!(response["result"]["panes"], 1, "{response}");
        let runtime = app.terminal_runtimes.get(&terminal_id).expect("a runtime");
        assert_eq!(runtime.current_size(), (24, 80), "herdr's own size again");
        finish(app);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_redraw_of_an_unknown_pane_is_refused() {
        let core = crate::pane::FakeCore::start();
        std::env::set_var("HC_SOCKET", &core.socket);
        let (mut app, _) = app_with_a_core_pane();
        let response = request(
            &mut app,
            Method::PaneRedraw(crate::api::schema::PaneRedrawParams {
                pane_id: Some("w9:p9".into()),
            }),
        );
        assert!(response.get("error").is_some(), "{response}");
        finish(app);
    }

    // Fork issue 523: with core's sizes in the pane's stream, the grid
    // follows them there, back to herdr's size when the small viewer
    // leaves, and the subscription's size event is no second source.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_core_pane_grid_follows_sizes_core_sends_in_its_stream() {
        let core = crate::pane::FakeCore::start_with(|config| config.resize_notifications = true);
        std::env::set_var("HC_SOCKET", &core.socket);
        let (mut app, terminal_id) = app_with_a_core_pane();
        let address = address_of(&app, &terminal_id);
        let channel = core.channel_of(1, &address).expect("the pane's channel");
        let size = |app: &App| {
            app.terminal_runtimes
                .get(&terminal_id)
                .expect("a runtime")
                .current_size()
        };
        let wait_for_size = |app: &App, want: (u16, u16)| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while size(app) != want {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the grid never took {want:?}: {:?}",
                    size(app)
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };

        core.send_resize(channel, 40, 12);
        wait_for_size(&app, (12, 40));
        app.handle_core_viewer(CoreViewerFact::Size(CoreSize {
            address,
            rows: 30,
            cols: 100,
        }));
        assert_eq!(size(&app), (12, 40), "the stream's size, not the event's");

        core.send_resize(channel, 80, 24);
        wait_for_size(&app, (24, 80));
        finish(app);
    }

    // Fork issue 556: a layout resize asks core and the grid takes the size
    // where core's stream says it, never before: what core sent until then
    // was drawn for the old size and would wrap in the new one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_layout_resize_waits_for_core_to_say_it_in_the_stream() {
        let core = crate::pane::FakeCore::start_with(|config| {
            config.size_control = true;
            config.features.push("size_control");
        });
        std::env::set_var("HC_SOCKET", &core.socket);
        let (app, terminal_id) = app_with_a_core_pane();
        let address = address_of(&app, &terminal_id);
        let channel = core.channel_of(1, &address).expect("the pane's channel");
        let runtime = app.terminal_runtimes.get(&terminal_id).expect("a runtime");
        let wait_for_size = |want: (u16, u16)| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while runtime.current_size() != want {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the grid never took {want:?}: {:?}",
                    runtime.current_size()
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        core.send_size_control(channel, 80, 24);
        wait_for_size((24, 80));

        runtime.resize(10, 40, 8, 16);
        assert_eq!(runtime.current_size(), (24, 80), "asked, not taken");
        core.send_size_control(channel, 40, 10);
        wait_for_size((10, 40));
        finish(app);
    }

    // A size for a terminal herdr does not show is dropped.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_size_for_another_terminal_changes_no_pane() {
        let core = crate::pane::FakeCore::start();
        std::env::set_var("HC_SOCKET", &core.socket);
        let (mut app, terminal_id) = app_with_a_core_pane();
        app.handle_core_viewer(CoreViewerFact::Size(CoreSize {
            address: "t99".into(),
            rows: 30,
            cols: 100,
        }));
        let runtime = app.terminal_runtimes.get(&terminal_id).expect("a runtime");
        assert_eq!(runtime.current_size(), (24, 80));
        finish(app);
    }

    fn request(app: &mut App, method: Method) -> serde_json::Value {
        let response = app.handle_api_request(Request {
            id: "req_viewer_draft".into(),
            method,
        });
        serde_json::from_str(&response).expect("a response")
    }

    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_millis() as u64)
            .unwrap_or(0)
    }

    /// Everything the pane's program was typed so far, as the fake core read
    /// it from the pane's stream (the first stream of the first connection).
    fn typed_so_far(core: &crate::pane::FakeCore) -> Vec<u8> {
        core.typed_on(1, "t1")
    }

    /// Waits until the core has read `needle` from the pane (the writer is a
    /// thread of its own), and returns what it has read.
    async fn typed_until(core: &crate::pane::FakeCore, needle: &[u8]) -> Vec<u8> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let typed = typed_so_far(core);
            if typed.windows(needle.len()).any(|window| window == needle) {
                return typed;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{needle:?} never arrived: {typed:?}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    // Rex viewer D7 (V15, G12), with the user's rule of 2026-12-03: a person typed
    // through a Rex block. A fresh draft holds a typed send back and types
    // nothing behind it; a stale one (stray keys, text meant for another
    // window) is cleared with ctrl-u and the message goes ahead; no draft, or
    // a core that says nothing, is today's behaviour. Keys are never held
    // back: ctrl-c is how a draft gets cleared.
    #[tokio::test(flavor = "multi_thread")]
    async fn typed_sends_wait_for_a_fresh_draft_and_clear_a_stale_one() {
        let core = crate::pane::FakeCore::start();
        std::env::set_var("HC_SOCKET", &core.socket);
        let (mut app, terminal_id) = app_with_a_core_pane();
        let address = address_of(&app, &terminal_id);
        let pane = app.state.workspaces[0].tabs[0].root_pane;
        let pane_id = app.pane_info(0, pane).expect("pane").pane_id;
        let draft = |draft: bool, at_ms: u64, draft_len: Option<u32>| {
            CoreViewerFact::Input(CoreViewerInput {
                address: address.clone(),
                draft,
                at_ms,
                draft_len,
            })
        };
        let text = |text: &str| {
            Method::PaneSendText(PaneSendTextParams {
                pane_id: pane_id.clone(),
                text: text.into(),
            })
        };

        // Core reported nothing: today's behaviour, no clearing.
        let response = request(&mut app, text("plain"));
        assert!(response.get("error").is_none(), "{response}");
        let typed = typed_until(&core, b"plain").await;
        assert!(
            !typed.contains(&0x15),
            "no ctrl-u without a draft: {typed:?}"
        );

        // A fresh draft: held, and nothing goes behind it.
        app.handle_core_viewer(draft(true, now_ms(), Some(40)));
        for method in [
            text("refused-text"),
            Method::PaneSendInput(PaneSendInputParams {
                pane_id: pane_id.clone(),
                text: "refused-input".into(),
                keys: vec!["Enter".into()],
            }),
        ] {
            let name = format!("{method:?}");
            let response = request(&mut app, method);
            assert_eq!(
                response["error"]["code"], "viewer_draft",
                "{name}: {response}"
            );
        }
        let keys = request(
            &mut app,
            Method::PaneSendKeys(PaneSendKeysParams {
                pane_id: pane_id.clone(),
                keys: vec!["C-c".into()],
            }),
        );
        assert!(keys.get("error").is_none(), "keys go through: {keys}");

        // A stale draft: cleared with ctrl-u, then the message.
        app.handle_core_viewer(draft(true, now_ms() - 200_000, Some(40)));
        let response = request(&mut app, text("after-stale"));
        assert!(response.get("error").is_none(), "{response}");
        let typed = typed_until(&core, b"after-stale").await;
        assert!(
            typed.windows(12).any(|w| w == b"\x15after-stale"),
            "ctrl-u right before the message: {typed:?}"
        );
        assert!(
            !typed.windows(7).any(|w| w == b"refused"),
            "nothing held back was typed: {typed:?}"
        );

        // Core says the line is empty: no clearing again.
        app.handle_core_viewer(draft(false, now_ms(), None));
        let before = typed_so_far(&core).iter().filter(|b| **b == 0x15).count();
        let response = request(&mut app, text("last"));
        assert!(response.get("error").is_none(), "{response}");
        let typed = typed_until(&core, b"last").await;
        assert_eq!(
            typed.iter().filter(|b| **b == 0x15).count(),
            before,
            "no ctrl-u with an empty line: {typed:?}"
        );
        finish(app);
    }
}
