use std::path::PathBuf;

use crate::api::schema::ResponseResult;
use crate::app::api::responses::{encode_error, encode_success};
use crate::app::state::PopupPaneState;
use crate::app::{App, Mode};
use crate::layout::PaneId;
use crate::pane::{PaneLaunchEnv, PtyReason, RuntimeChoice};
use crate::popup_size::{resolve_popup_geometry, PopupSize};
use crate::terminal::{TerminalId, TerminalRuntime, TerminalState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PopupGeometry {
    pub width: Option<PopupSize>,
    pub height: Option<PopupSize>,
}

impl PopupGeometry {
    pub(super) fn of(binding: &crate::config::CustomCommandKeybind) -> Self {
        Self {
            width: binding.width,
            height: binding.height,
        }
    }
}

impl App {
    pub(crate) fn close_popup_pane(&mut self) -> bool {
        let Some(popup) = self.state.popup_pane.take() else {
            return false;
        };
        self.end_popup(popup);
        self.popup_changed();
        true
    }

    pub(crate) fn close_hidden_popup(&mut self) -> bool {
        let hidden = self.state.hidden_popup.take();
        hidden.map(|popup| self.end_popup(popup)).is_some()
    }

    /// The program of a popup or of the spare ended by itself. False when
    /// `pane_id` is neither.
    pub(crate) fn popup_program_ended(&mut self, pane_id: PaneId) -> bool {
        let runs_in = |popup: &Option<PopupPaneState>| {
            popup.as_ref().is_some_and(|popup| popup.pane_id == pane_id)
        };
        if runs_in(&self.state.popup_pane) {
            self.close_popup_pane()
        } else if runs_in(&self.state.hidden_popup) {
            self.close_hidden_popup()
        } else {
            self.spare_terminal(pane_id).is_some() && self.spare.take().is_some()
        }
    }

    fn end_popup(&mut self, popup: PopupPaneState) {
        self.state
            .direct_attach_resize_locks
            .remove(&popup.terminal_id);
        self.state.terminals.remove(&popup.terminal_id);
        self.shutdown_terminal_runtime(popup.terminal_id);
    }

    fn popup_changed(&mut self) {
        self.state.mode = if self.state.active.is_some() {
            Mode::Terminal
        } else {
            Mode::Navigate
        };
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
    }

    /// Whether only the popup's shell runs and its line editor waits at the
    /// prompt. False when that cannot be found out.
    pub(crate) fn popup_shell_is_alone(&self, popup: &PopupPaneState) -> bool {
        self.terminal_runtimes
            .get(&popup.terminal_id)
            .and_then(TerminalRuntime::child_pid)
            .and_then(super::idle_move::lone_shell)
            .is_some_and(crate::platform::line_editor_active)
    }

    /// What runs in the hidden popup, for a refusal to end it.
    pub(crate) fn hidden_popup_program(&self, popup: &PopupPaneState) -> String {
        if self.popup_shell_is_alone(popup) {
            return "finished".to_owned();
        }
        self.terminal_runtimes
            .get(&popup.terminal_id)
            .and_then(TerminalRuntime::child_pid)
            .and_then(crate::detect::foreground_program_name)
            .unwrap_or_else(|| "a program".to_owned())
    }

    /// Takes the open popup off the screen (openspec/changes/warm-terminal
    /// D3): ended when its shell is alone or no key would bring it back, else
    /// hidden. False when it stays open, as another popup is hidden already.
    pub(crate) fn put_popup_away(&mut self) -> bool {
        let Some(popup) = self.state.popup_pane.as_ref() else {
            return false;
        };
        if popup.command.is_none() || self.popup_shell_is_alone(popup) {
            return self.close_popup_pane();
        }
        if self.state.hidden_popup.is_some() {
            return false;
        }
        self.state.hidden_popup = self.state.popup_pane.take();
        self.popup_changed();
        true
    }

    /// The key of a popup command: puts its popup away, brings its hidden one
    /// back, or opens one.
    pub(crate) fn toggle_popup_command(
        &mut self,
        binding: &crate::config::CustomCommandKeybind,
    ) -> std::io::Result<()> {
        let is_own = |popup: &Option<PopupPaneState>| {
            popup
                .as_ref()
                .is_some_and(|popup| self.is_popup_of(popup, binding))
        };
        if is_own(&self.state.popup_pane) {
            return if self.put_popup_away() {
                Ok(())
            } else {
                Err(std::io::Error::other(
                    "a program runs here and another terminal is hidden already; show that one with its key and close it",
                ))
            };
        }
        if self.state.popup_pane.is_none() && is_own(&self.state.hidden_popup) {
            self.state.popup_pane = self.state.hidden_popup.take();
            self.popup_changed();
            return Ok(());
        }
        self.spawn_popup_shell_command(binding)?;
        if let Some(popup) = self.state.popup_pane.as_mut() {
            popup.command = Some(binding.clone());
        }
        if binding.spare {
            self.request_spare(binding.clone(), super::spare::START_AFTER);
        }
        Ok(())
    }

    /// `popup.close`: the open popup, else a hidden one whose shell is alone.
    /// A program that runs where nobody sees it is not ended in passing.
    pub(crate) fn handle_popup_close(&mut self, id: String) -> String {
        if !self.close_popup_pane() {
            if let Some(program) = self.state.hidden_popup.as_ref().and_then(|popup| {
                (!self.popup_shell_is_alone(popup)).then(|| self.hidden_popup_program(popup))
            }) {
                return encode_error(
                    id,
                    "popup_busy",
                    format!(
                        "{program} runs in the hidden terminal; show it with its key, or end it with: {} popup close --hidden",
                        crate::build_info::program_name()
                    ),
                );
            }
            if !self.close_hidden_popup() {
                return encode_error(id, "popup_not_open", "no popup is open");
            }
        }
        encode_success(id, ResponseResult::Ok {})
    }

    /// `popup.close_hidden`: ends the hidden popup with whatever runs in it.
    pub(crate) fn handle_popup_close_hidden(&mut self, id: String) -> String {
        if self.close_hidden_popup() {
            encode_success(id, ResponseResult::Ok {})
        } else {
            encode_error(id, "popup_not_open", "no popup is hidden")
        }
    }

    /// Refusal text for opening a popup while one is already open: says where
    /// the open popup is and how to close it, since its viewer may be in
    /// another window.
    pub(crate) fn popup_busy_message(&self, what: &str) -> String {
        match self.popup_location_hint.as_deref() {
            Some(location) => format!(
                "{what} in {location}; close it with: {} popup close",
                crate::build_info::program_name()
            ),
            None => format!(
                "{what}; close it with: {} popup close",
                crate::build_info::program_name()
            ),
        }
    }

    fn spawn_popup_shell_command(
        &mut self,
        binding: &crate::config::CustomCommandKeybind,
    ) -> std::io::Result<()> {
        let (env, spare_cwd) = self.custom_command_env();
        let spare_cwd = spare_cwd.filter(|_| binding.spare);
        let active_env = env.clone();
        self.spawn_popup_command(
            None,
            env,
            PopupGeometry::of(binding),
            |rows, cols, cwd, launch_env, app| {
                if let Some(shell) = spare_cwd
                    .and_then(|cwd| app.wake_spare(binding, (rows, cols), &cwd, &active_env))
                {
                    return Ok((shell.pane_id, shell.terminal_id, shell.runtime, None));
                }
                let pane_id = PaneId::alloc();
                app.spawn_popup_shell(pane_id, (rows, cols), cwd, &binding.command, launch_env)
                    .map(|runtime| (pane_id, TerminalId::alloc(), runtime, None))
            },
        )
    }

    /// The shell of a popup command, on this server's own PTY whether it is a
    /// spare or not: how long it lives must not depend on which one was ready.
    pub(super) fn spawn_popup_shell(
        &self,
        pane_id: PaneId,
        (rows, cols): (u16, u16),
        cwd: PathBuf,
        command: &str,
        launch_env: &PaneLaunchEnv,
    ) -> std::io::Result<TerminalRuntime> {
        TerminalRuntime::spawn_shell_command(
            pane_id,
            rows,
            cols,
            cwd,
            command,
            launch_env,
            crate::pane::AgentDetection::Disabled,
            RuntimeChoice::Pty(PtyReason::Popup),
            self.state.pane_scrollback_limit_bytes,
            self.state.host_terminal_theme,
            self.pane_host_terminal_appearance(),
            self.event_tx.clone(),
            self.render_notify.clone(),
            self.render_dirty.clone(),
        )
    }

    pub(crate) fn spawn_popup_argv_command(
        &mut self,
        argv: &[String],
        cwd: Option<PathBuf>,
        extra_env: Vec<(String, String)>,
        geometry: PopupGeometry,
    ) -> std::io::Result<()> {
        self.spawn_popup_command(
            cwd,
            extra_env,
            geometry,
            |rows, cols, cwd, launch_env, app| {
                let pane_id = PaneId::alloc();
                TerminalRuntime::spawn_argv_command(
                    pane_id,
                    rows,
                    cols,
                    cwd,
                    argv,
                    launch_env,
                    crate::pane::AgentDetection::Disabled,
                    RuntimeChoice::for_argv(argv).soon(),
                    app.state.pane_scrollback_limit_bytes,
                    app.state.host_terminal_theme,
                    app.pane_host_terminal_appearance(),
                    app.event_tx.clone(),
                    app.render_notify.clone(),
                    app.render_dirty.clone(),
                )
                .map(|runtime| (pane_id, TerminalId::alloc(), runtime, Some(argv.to_vec())))
            },
        )
    }

    fn spawn_popup_command<F>(
        &mut self,
        cwd: Option<PathBuf>,
        extra_env: Vec<(String, String)>,
        geometry: PopupGeometry,
        spawn: F,
    ) -> std::io::Result<()>
    where
        F: FnOnce(
            u16,
            u16,
            PathBuf,
            &PaneLaunchEnv,
            &mut App,
        )
            -> std::io::Result<(PaneId, TerminalId, TerminalRuntime, Option<Vec<String>>)>,
    {
        if self.state.popup_pane.is_some() {
            return Err(std::io::Error::other(
                self.popup_busy_message("popup already open"),
            ));
        }
        let Some(ws_idx) = self.state.active else {
            return Err(std::io::Error::other("no active workspace"));
        };
        let ws = self
            .state
            .workspaces
            .get(ws_idx)
            .ok_or_else(|| std::io::Error::other("active workspace disappeared"))?;
        let active_tab = ws
            .active_tab()
            .ok_or_else(|| std::io::Error::other("active tab disappeared"))?;
        let focused_pane = ws
            .focused_pane_id()
            .ok_or_else(|| std::io::Error::other("active tab has no focused pane"))?;
        let cwd = cwd.or_else(|| {
            active_tab.opening_cwd_for_pane(
                focused_pane,
                &self.state.terminals,
                &self.terminal_runtimes,
            )
        });
        let cwd = cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| "/".into()));
        let launch_env = PaneLaunchEnv::from_extra(extra_env).without_pane_identity();
        let Some((rows, cols)) = self.popup_grid(geometry) else {
            return Err(std::io::Error::other("terminal area too small for popup"));
        };
        let (pane_id, terminal_id, runtime, launch_argv) =
            spawn(rows, cols, cwd.clone(), &launch_env, self)?;
        let terminal = match launch_argv {
            Some(argv) => TerminalState::new(terminal_id.clone(), cwd).with_launch_argv(argv),
            None => TerminalState::new(terminal_id.clone(), cwd),
        };
        self.terminal_runtimes.insert(terminal_id.clone(), runtime);
        self.state.terminals.insert(terminal_id.clone(), terminal);
        self.state.popup_pane = Some(PopupPaneState {
            pane_id,
            terminal_id,
            width: geometry.width,
            height: geometry.height,
            plugin_id: None,
            command: None,
        });
        self.state.mode = Mode::Terminal;
        Ok(())
    }

    /// Rows and columns inside a popup of this size opened now.
    pub(super) fn popup_grid(&self, geometry: PopupGeometry) -> Option<(u16, u16)> {
        let terminal_area = if self.state.view.terminal_area.width >= 4
            && self.state.view.terminal_area.height >= 4
        {
            self.state.view.terminal_area
        } else {
            let (cols, rows) = self.state.headless_size;
            ratatui::layout::Rect::new(0, 0, cols, rows)
        };
        let inner = resolve_popup_geometry(geometry.width, geometry.height, terminal_area)?.inner;
        Some((inner.height, inner.width))
    }
}

#[cfg(test)]
impl App {
    pub(crate) fn install_test_popup_runtime(
        &mut self,
        runtime: TerminalRuntime,
    ) -> (PaneId, TerminalId) {
        let pane_id = PaneId::alloc();
        let terminal_id = TerminalId::alloc();
        self.terminal_runtimes.insert(terminal_id.clone(), runtime);
        self.state.terminals.insert(
            terminal_id.clone(),
            TerminalState::new(terminal_id.clone(), PathBuf::from("/popup")),
        );
        self.state.popup_pane = Some(PopupPaneState {
            pane_id,
            terminal_id: terminal_id.clone(),
            width: None,
            height: None,
            plugin_id: None,
            command: None,
        });
        (pane_id, terminal_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_popup() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("popup")];
        app.state.active = Some(0);
        app.state.selected = 0;
        let terminal_id = TerminalId::alloc();
        app.state.terminals.insert(
            terminal_id.clone(),
            TerminalState::new(terminal_id.clone(), PathBuf::from("/popup")),
        );
        app.state.popup_pane = Some(PopupPaneState {
            pane_id: PaneId::alloc(),
            terminal_id,
            width: None,
            height: None,
            plugin_id: None,
            command: None,
        });
        app
    }

    #[test]
    fn close_popup_uses_terminal_mode_with_active_workspace() {
        let mut app = app_with_popup();
        app.state.mode = Mode::Navigate;

        assert!(app.close_popup_pane());

        assert_eq!(app.state.mode, Mode::Terminal);
    }

    #[test]
    fn close_popup_uses_navigate_mode_without_active_workspace() {
        let mut app = app_with_popup();
        app.state.workspaces.clear();
        app.state.active = None;
        app.state.mode = Mode::Navigate;

        assert!(app.close_popup_pane());

        assert_eq!(app.state.mode, Mode::Navigate);
    }

    #[test]
    fn close_popup_clears_direct_attach_resize_lock() {
        let mut app = app_with_popup();
        let terminal_id = app.state.popup_pane.as_ref().unwrap().terminal_id.clone();
        app.state
            .direct_attach_resize_locks
            .insert(terminal_id.clone());

        assert!(app.close_popup_pane());

        assert!(!app.state.direct_attach_resize_locks.contains(&terminal_id));
    }

    #[test]
    fn popup_survives_background_workspace_removal() {
        let mut app = app_with_popup();
        app.state.workspaces.clear();
        app.state.active = None;

        app.state.assert_invariants_for_test();

        assert!(app.state.popup_pane.is_some());
    }

    #[test]
    fn popup_close_api_closes_only_active_popup() {
        let mut app = app_with_popup();
        let close = || crate::api::schema::Request {
            id: "close-popup".into(),
            method: crate::api::schema::Method::PopupClose(
                crate::api::schema::EmptyParams::default(),
            ),
        };

        let response = app.handle_api_request(close());
        let response: crate::api::schema::SuccessResponse =
            serde_json::from_str(&response).unwrap();
        assert_eq!(response.result, crate::api::schema::ResponseResult::Ok {});

        let response = app.handle_api_request(close());
        let response: crate::api::schema::ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(response.error.code, "popup_not_open");
    }

    fn plugin_popup_close(plugin_id: &str) -> crate::api::schema::Request {
        crate::api::schema::Request {
            id: "close-plugin-popup".into(),
            method: crate::api::schema::Method::PluginPopupClose(
                crate::api::schema::PluginPopupCloseParams {
                    plugin_id: plugin_id.into(),
                },
            ),
        }
    }

    fn error_code(response: &str) -> String {
        serde_json::from_str::<crate::api::schema::ErrorResponse>(response)
            .unwrap_or_else(|err| panic!("expected error, got {response}: {err}"))
            .error
            .code
    }

    #[test]
    fn plugin_popup_close_closes_only_the_popup_that_plugin_opened() {
        let mut app = app_with_popup();
        app.state.popup_pane.as_mut().unwrap().plugin_id = Some("example.desk".into());

        let refused = app.handle_api_request(plugin_popup_close("example.other"));
        assert_eq!(error_code(&refused), "popup_not_owned");
        assert!(
            app.state.popup_pane.is_some(),
            "another plugin's popup stays open"
        );

        let closed = app.handle_api_request(plugin_popup_close("example.desk"));
        let closed: crate::api::schema::SuccessResponse = serde_json::from_str(&closed).unwrap();
        assert_eq!(closed.result, crate::api::schema::ResponseResult::Ok {});
        assert!(app.state.popup_pane.is_none());

        let none_open = app.handle_api_request(plugin_popup_close("example.desk"));
        assert_eq!(error_code(&none_open), "popup_not_open");
    }

    #[test]
    fn plugin_popup_close_leaves_a_keybinding_popup_open() {
        let mut app = app_with_popup();
        assert_eq!(app.state.popup_pane.as_ref().unwrap().plugin_id, None);

        let refused = app.handle_api_request(plugin_popup_close("example.desk"));

        assert_eq!(error_code(&refused), "popup_not_owned");
        assert!(app.state.popup_pane.is_some());
    }

    #[test]
    fn plugin_popup_close_rejects_an_invalid_plugin_id() {
        let mut app = app_with_popup();

        let refused = app.handle_api_request(plugin_popup_close("not a plugin id"));

        assert_eq!(error_code(&refused), "invalid_plugin_id");
        assert!(app.state.popup_pane.is_some());
    }

    #[test]
    fn opening_a_popup_while_one_is_open_names_its_location_and_the_close_command() {
        let mut app = app_with_popup();
        let binding = crate::config::CustomCommandKeybind {
            bindings: crate::config::ActionKeybinds::prefix("t"),
            label: "prefix+t".into(),
            command: "true".into(),
            action: crate::config::CustomCommandAction::Popup,
            description: None,
            width: None,
            height: None,
            spare: false,
        };
        app.popup_location_hint = Some("tab \"2\" of workspace \"popup\"".into());

        let error = app
            .toggle_popup_command(&binding)
            .expect_err("a second popup is refused");

        assert_eq!(
            error.to_string(),
            "popup already open in tab \"2\" of workspace \"popup\"; close it with: herdr popup close"
        );
        app.popup_location_hint = None;
        let error = app
            .toggle_popup_command(&binding)
            .expect_err("a second popup is refused");
        assert_eq!(
            error.to_string(),
            "popup already open; close it with: herdr popup close"
        );
    }
}
