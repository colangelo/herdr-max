//! Core panes follow the size another viewer gave their terminal
//! (openspec/changes/rex-viewer-over-herdr-core, D3): the grid, and so
//! detection and `pane read`, match what the program draws. Nothing is sent
//! back to core; herdr sizes the terminal again when its own rect changes.
//! Unix only, like the core backend.

use super::App;
use crate::pane::CoreSize;

impl App {
    pub(super) fn handle_core_size(&mut self, size: CoreSize) {
        // A view follows its far terminals through its own watcher.
        if self.view.is_some() {
            return;
        }
        let Some(terminal_id) = self
            .terminal_runtimes
            .iter()
            .map(|(id, _)| id)
            .find(|id| self.primary_core_address(id).as_deref() == Some(size.address.as_str()))
            .cloned()
        else {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::api::RespawnTarget;

    /// One workspace whose only pane runs in a fake core, sized as herdr's
    /// layout would size it.
    fn app_with_a_core_pane() -> (App, crate::terminal::TerminalId) {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        crate::pane::set_preferred_runtime(true);
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("sizes")];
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

    // Rex viewer D3 (V7): a Rex block running `hc attach` sizes the terminal.
    // herdr's grid follows, so detection and `pane read` see the screen the
    // program draws, and the layout asking for herdr's rect again does not
    // take it back.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_core_pane_grid_follows_the_size_another_viewer_gave_its_terminal() {
        let core = crate::pane::FakeCore::start();
        std::env::set_var("HC_SOCKET", &core.socket);
        let (mut app, terminal_id) = app_with_a_core_pane();
        let address = app
            .primary_core_address(&terminal_id)
            .expect("a primary address");
        let revision = app.state.terminals[&terminal_id].revision;

        app.handle_core_size(CoreSize {
            address,
            rows: 30,
            cols: 100,
        });

        let runtime = app.terminal_runtimes.get(&terminal_id).expect("a runtime");
        assert_eq!(runtime.current_size(), (30, 100));
        runtime.resize(24, 80, 8, 16);
        assert_eq!(runtime.current_size(), (30, 100), "the same rect again");
        assert!(app.state.terminals[&terminal_id].revision > revision);
        runtime.resize(20, 70, 8, 16);
        assert_eq!(runtime.current_size(), (20, 70), "a new rect is herdr's");
        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    // A size for a terminal herdr does not show is dropped.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_size_for_another_terminal_changes_no_pane() {
        let core = crate::pane::FakeCore::start();
        std::env::set_var("HC_SOCKET", &core.socket);
        let (mut app, terminal_id) = app_with_a_core_pane();
        app.handle_core_size(CoreSize {
            address: "t99".into(),
            rows: 30,
            cols: 100,
        });
        let runtime = app.terminal_runtimes.get(&terminal_id).expect("a runtime");
        assert_eq!(runtime.current_size(), (24, 80));
        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }
}
