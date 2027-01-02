use super::*;
use crate::api::schema::{Method, Request};

struct TwoClients {
    server: HeadlessServer,
    first_tab_id: String,
    second_tab_id: String,
    first_pane_id: String,
    /// Held so the test clients' writers stay open for the whole test.
    _receivers: Vec<std::sync::mpsc::Receiver<Vec<u8>>>,
}

/// One workspace with two tabs; client 31 (A) sits on tab 1 and client 32 (B) on
/// tab 2. Client 32 attached last, so it starts as the foreground client.
fn two_clients_on_different_tabs() -> TwoClients {
    two_clients_of(test_headless_server())
}

fn two_clients_of(mut server: HeadlessServer) -> TwoClients {
    let mut workspace = crate::workspace::Workspace::test_new("popup-owner");
    let first_pane = workspace.tabs[0].root_pane;
    let second_tab = workspace.test_add_tab(Some("second"));
    let second_pane = workspace.tabs[second_tab].root_pane;
    workspace.insert_test_runtime(
        first_pane,
        crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 23, b"FIRST"),
    );
    workspace.insert_test_runtime(
        second_pane,
        crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 23, b"SECOND"),
    );
    server.app.state.workspaces = vec![workspace];
    server.app.state.active = Some(0);
    server.app.state.selected = 0;
    server.app.state.mode = crate::app::Mode::Terminal;
    let first_tab_id = server.app.public_tab_id(0, 0).unwrap();
    let second_tab_id = server.app.public_tab_id(0, second_tab).unwrap();
    let first_pane_id = server.app.public_pane_id(0, first_pane).unwrap();

    let (first_control, first_render) = connect_matching_test_shell(&mut server, 31);
    let (second_control, second_render) = connect_matching_test_shell(&mut server, 32);
    let _ = first_control.recv().expect("first snapshot");
    let _ = second_control.recv().expect("second snapshot");
    assert!(server.focus_shell_client_on_tab(32, &second_tab_id));
    TwoClients {
        server,
        first_tab_id,
        second_tab_id,
        first_pane_id,
        _receivers: vec![first_control, first_render, second_control, second_render],
    }
}

fn client_request(server: &mut HeadlessServer, client_id: u64, method: Method) -> String {
    let (respond_to, response_rx) = std::sync::mpsc::channel();
    server.handle_client_shell_api_request(
        client_id,
        crate::api::ApiRequestMessage {
            request: Request {
                id: "client-request".into(),
                method,
            },
            respond_to,
            response_write_complete: None,
        },
    );
    response_rx.recv().expect("client request response")
}

#[cfg(unix)]
fn public_request(server: &mut HeadlessServer, method: Method) -> String {
    let (respond_to, response_rx) = std::sync::mpsc::channel();
    server.handle_api_request_with_shutdown_check(crate::api::ApiRequestMessage {
        request: Request {
            id: "public-request".into(),
            method,
        },
        respond_to,
        response_write_complete: None,
    });
    response_rx.recv().expect("public request response")
}

/// Client B navigates last (so the server's focused tab is B's), then the user
/// types in client A, which is therefore the foreground client.
fn navigate_in_b_then_type_in_a(fixture: &mut TwoClients) {
    let second_tab_id = fixture.second_tab_id.clone();
    let response = client_request(
        &mut fixture.server,
        32,
        Method::TabFocus(crate::api::schema::TabTarget {
            tab_id: second_tab_id.clone(),
        }),
    );
    assert!(response.contains("\"result\""), "{response}");
    fixture
        .server
        .handle_server_event(ServerEvent::ClientShellPaneInput {
            client_id: 31,
            pane_id: fixture.first_pane_id.clone(),
            events: vec![crate::protocol::ClientPaneInputEvent::TextCommit(
                "typed-in-A".into(),
            )],
        });
}

#[tokio::test]
async fn typing_in_a_client_makes_it_foreground_while_the_server_focus_stays_elsewhere() {
    let mut fixture = two_clients_on_different_tabs();

    navigate_in_b_then_type_in_a(&mut fixture);

    // The facts the issue relies on: A is foreground, tab 2 is still the
    // server-wide focused tab.
    assert_eq!(fixture.server.foreground_client_id, Some(31));
    assert_eq!(
        fixture
            .server
            .default_shell_target()
            .and_then(|target| fixture
                .server
                .app
                .public_tab_id(target.workspace_index, target.tab_index)),
        Some(fixture.second_tab_id.clone())
    );
    assert_eq!(
        fixture.server.api_popup_owner_tab_id(),
        Some(fixture.first_tab_id.clone())
    );
    shutdown_test_runtimes(&mut fixture.server);
}

#[tokio::test]
async fn api_popup_owner_is_none_without_a_shell_client() {
    let mut server = test_headless_server();
    server.app.state.workspaces = vec![crate::workspace::Workspace::test_new("no-clients")];
    server.app.state.active = Some(0);

    assert_eq!(server.api_popup_owner_tab_id(), None);
}

#[cfg(unix)]
mod end_to_end {
    use super::*;
    use crate::api::schema::{
        ErrorResponse, PluginLinkParams, PluginPaneOpenParams, PluginPopupCloseParams,
        ResponseResult, SuccessResponse,
    };

    fn link_popup_plugin(server: &mut HeadlessServer, name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "herdr-popup-owner-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("herdr-plugin.toml"),
            format!(
                r#"
id = "example.{name}"
name = "Popup Owner Plugin"
version = "0.1.0"
min_herdr_version = "0.6.10"
platforms = ["linux", "macos"]

[[panes]]
id = "desk"
title = "Desk"
placement = "popup"
command = ["sh", "-c", "sleep 30"]
"#
            ),
        )
        .unwrap();
        let linked = server.app.handle_api_request(Request {
            id: "link".into(),
            method: Method::PluginLink(PluginLinkParams {
                path: root.display().to_string(),
                enabled: true,
                source: None,
            }),
        });
        assert!(linked.contains("plugin_linked"), "{linked}");
        root
    }

    fn open_popup(plugin: &str) -> Method {
        Method::PluginPaneOpen(PluginPaneOpenParams {
            plugin_id: format!("example.{plugin}"),
            entrypoint: "desk".into(),
            placement: None,
            width: None,
            height: None,
            workspace_id: None,
            target_pane_id: None,
            direction: None,
            cwd: None,
            focus: false,
            env: std::collections::HashMap::new(),
        })
    }

    fn assert_ok(response: &str) {
        let success: SuccessResponse = serde_json::from_str(response)
            .unwrap_or_else(|err| panic!("expected success, got {response}: {err}"));
        assert_eq!(success.result, ResponseResult::Ok {});
    }

    fn error_of(response: &str) -> ErrorResponse {
        serde_json::from_str(response)
            .unwrap_or_else(|err| panic!("expected error, got {response}: {err}"))
    }

    #[tokio::test]
    async fn api_opened_popup_lands_on_the_tab_of_the_client_being_typed_in() {
        let mut fixture = two_clients_on_different_tabs();
        let root = link_popup_plugin(&mut fixture.server, "owner-api");
        navigate_in_b_then_type_in_a(&mut fixture);

        let response = public_request(&mut fixture.server, open_popup("owner-api"));

        assert_ok(&response);
        assert_eq!(
            fixture.server.popup_owner_tab_id,
            Some(fixture.first_tab_id.clone())
        );
        shutdown_test_runtimes(&mut fixture.server);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn api_opened_popup_without_a_shell_client_falls_back_to_the_focused_tab() {
        let mut fixture = two_clients_on_different_tabs();
        let root = link_popup_plugin(&mut fixture.server, "owner-fallback");
        fixture.server.app.state.workspaces[0].switch_tab(1);
        assert!(fixture
            .server
            .handle_server_event(ServerEvent::ClientDisconnected { client_id: 31 }));
        assert!(fixture
            .server
            .handle_server_event(ServerEvent::ClientDisconnected { client_id: 32 }));
        assert_eq!(fixture.server.foreground_client_id, None);

        let response = public_request(&mut fixture.server, open_popup("owner-fallback"));

        assert_ok(&response);
        assert_eq!(
            fixture.server.popup_owner_tab_id,
            Some(fixture.second_tab_id.clone())
        );
        shutdown_test_runtimes(&mut fixture.server);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn popup_opened_from_a_clients_own_request_keeps_that_clients_tab() {
        let mut fixture = two_clients_on_different_tabs();
        let root = link_popup_plugin(&mut fixture.server, "owner-client");
        navigate_in_b_then_type_in_a(&mut fixture);
        assert_eq!(fixture.server.foreground_client_id, Some(31));

        // Client B asks for the popup itself, as its popup key would.
        let response = client_request(&mut fixture.server, 32, open_popup("owner-client"));

        assert_ok(&response);
        assert_eq!(
            fixture.server.popup_owner_tab_id,
            Some(fixture.second_tab_id.clone())
        );
        shutdown_test_runtimes(&mut fixture.server);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn closing_by_plugin_only_closes_the_popup_that_plugin_opened() {
        let mut fixture = two_clients_on_different_tabs();
        let root = link_popup_plugin(&mut fixture.server, "owner-close");
        navigate_in_b_then_type_in_a(&mut fixture);
        assert_ok(&public_request(
            &mut fixture.server,
            open_popup("owner-close"),
        ));
        assert_eq!(
            fixture
                .server
                .app
                .state
                .popup_pane
                .as_ref()
                .and_then(|popup| popup.plugin_id.as_deref()),
            Some("example.owner-close")
        );

        let refused = error_of(&public_request(
            &mut fixture.server,
            Method::PluginPopupClose(PluginPopupCloseParams {
                plugin_id: "example.somebody-else".into(),
            }),
        ));

        assert_eq!(refused.error.code, "popup_not_owned");
        assert!(fixture.server.app.state.popup_pane.is_some());
        assert!(fixture.server.popup_owner_tab_id.is_some());

        assert_ok(&public_request(
            &mut fixture.server,
            Method::PluginPopupClose(PluginPopupCloseParams {
                plugin_id: "example.owner-close".into(),
            }),
        ));

        assert!(fixture.server.app.state.popup_pane.is_none());
        assert_eq!(fixture.server.popup_owner_tab_id, None);
        let none_open = error_of(&public_request(
            &mut fixture.server,
            Method::PopupClose(crate::api::schema::EmptyParams::default()),
        ));
        assert_eq!(none_open.error.code, "popup_not_open");
        shutdown_test_runtimes(&mut fixture.server);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn popup_busy_refusal_names_the_popups_tab_and_the_close_command() {
        let mut fixture = two_clients_on_different_tabs();
        let root = link_popup_plugin(&mut fixture.server, "owner-busy");
        navigate_in_b_then_type_in_a(&mut fixture);
        assert_ok(&public_request(
            &mut fixture.server,
            open_popup("owner-busy"),
        ));

        // The next open, from client B's key, hits the single popup slot.
        let busy = error_of(&client_request(
            &mut fixture.server,
            32,
            open_popup("owner-busy"),
        ));

        assert_eq!(busy.error.code, "ui_busy");
        assert!(
            busy.error.message.contains("tab \"1\""),
            "{}",
            busy.error.message
        );
        assert!(
            busy.error.message.contains("herdr popup close"),
            "{}",
            busy.error.message
        );
        shutdown_test_runtimes(&mut fixture.server);
        let _ = std::fs::remove_dir_all(root);
    }
}

// The key of a popup command (openspec/changes/warm-terminal D2, D3).
#[cfg(unix)]
mod popup_key {
    use super::*;
    use crate::app::spare::tests::wait;

    /// At its prompt: a press ends it. A shell that reads no setup file.
    const SHELL: &str = "exec bash --noprofile --norc -i";
    /// Runs a program, then a shell waits, alone, below what was written.
    const RUNS: &str = "sleep 600; echo written; exec bash --noprofile --norc -i";

    fn two_clients_with(command: &str) -> TwoClients {
        let config: crate::config::Config = toml::from_str(&format!(
            "[[keys.command]]\nkey = \"alt+j\"\ntype = \"popup\"\ncommand = \"{command}\"\n"
        ))
        .unwrap();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        two_clients_of(test_headless_server_from_app(crate::app::App::new(
            &config,
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        )))
    }

    /// The key, pressed in the window of `client_id`.
    fn press(server: &mut HeadlessServer, client_id: u64) {
        let command_id = server.app.client_shell_command_manifest()[0]
            .command_id
            .clone();
        let response = client_request(
            server,
            client_id,
            Method::CommandInvoke(crate::api::schema::CommandInvokeParams {
                command_id,
                workspace_id: None,
                tab_id: None,
                pane_id: None,
                selection: None,
            }),
        );
        assert!(response.contains("\"result\""), "{response}");
    }

    fn popup(server: &HeadlessServer) -> &crate::terminal::TerminalRuntime {
        let state = &server.app.state;
        let popup = state.popup_pane.as_ref().or(state.hidden_popup.as_ref());
        server
            .app
            .terminal_runtimes
            .get(&popup.expect("a popup").terminal_id)
            .unwrap()
    }

    fn popup_pid(server: &HeadlessServer) -> u32 {
        popup(server).child_pid().expect("its program")
    }

    async fn wait_alone(server: &HeadlessServer) {
        wait("the shell is alone", || {
            let state = &server.app.state;
            let popup = state.popup_pane.as_ref().or(state.hidden_popup.as_ref());
            server.app.popup_shell_is_alone(popup.unwrap())
        })
        .await;
    }

    /// Opens `RUNS` in the window of `client_id`; its program runs.
    async fn open_program(server: &mut HeadlessServer, client_id: u64) -> u32 {
        press(server, client_id);
        let pid = popup_pid(server);
        wait("the program runs", || {
            crate::detect::foreground_program_name(pid).as_deref() == Some("sleep")
        })
        .await;
        pid
    }

    /// Ends the program that runs in the popup, not its shell.
    async fn end_program(server: &HeadlessServer) {
        let shell = popup_pid(server);
        let mut program = crate::platform::session_processes(shell);
        program.retain(|pid| *pid != shell);
        crate::platform::signal_processes(&program, crate::platform::Signal::Terminate);
        wait_alone(server).await;
    }

    fn close_first_tab(fixture: &mut TwoClients) {
        let response = client_request(
            &mut fixture.server,
            31,
            Method::TabClose(crate::api::schema::TabCloseParams {
                tab_id: fixture.first_tab_id.clone(),
                force: false,
            }),
        );
        assert!(response.contains("\"result\""), "{response}");
    }

    #[tokio::test]
    async fn a_hidden_popup_outlives_its_tab_and_comes_back_in_another_window() {
        let mut fixture = two_clients_with(RUNS);
        let second_tab_id = fixture.second_tab_id.clone();
        let server = &mut fixture.server;
        let pid = open_program(server, 31).await;
        assert_eq!(
            server.popup_owner_tab_id.as_ref(),
            Some(&fixture.first_tab_id)
        );
        let size = popup(server).current_size();

        press(server, 31);

        assert!(server.app.state.popup_pane.is_none());
        assert_eq!(server.popup_owner_tab_id, None);
        close_first_tab(&mut fixture);
        let server = &mut fixture.server;
        assert!(server.app.state.hidden_popup.is_some());
        end_program(server).await;
        assert!(server.app.state.hidden_popup.is_some());
        server.handle_server_event(ServerEvent::ClientShellResize {
            client_id: 32,
            surface_cols: 120,
            surface_rows: 40,
            cell_width_px: 0,
            cell_height_px: 0,
            pixel_mouse: false,
        });
        assert_eq!(popup(server).current_size(), size, "it keeps its size");

        press(server, 32);
        server.render_and_stream();

        assert_eq!(server.popup_owner_tab_id, Some(second_tab_id));
        assert_eq!(popup_pid(server), pid);
        assert_ne!(popup(server).current_size(), size, "the window's size");
        wait("its output", || {
            popup(server).visible_text().contains("written")
        })
        .await;
        press(server, 32);
        assert!(server.app.state.popup_pane.is_none());
        assert!(
            server.app.state.hidden_popup.is_none(),
            "the shell was alone"
        );
        server.app.pane_closes.all().wait_for_all();
        assert!(!crate::platform::process_running(pid));
    }

    #[tokio::test]
    async fn closing_the_tab_of_an_open_popup_ends_a_shell_and_hides_a_program() {
        for (command, survives) in [(SHELL, false), (RUNS, true)] {
            let mut fixture = two_clients_with(command);
            let pid = if survives {
                open_program(&mut fixture.server, 31).await
            } else {
                press(&mut fixture.server, 31);
                wait_alone(&fixture.server).await;
                popup_pid(&fixture.server)
            };

            close_first_tab(&mut fixture);

            let state = &fixture.server.app.state;
            assert!(state.popup_pane.is_none(), "{command}");
            assert_eq!(state.hidden_popup.is_some(), survives, "{command}");
            fixture.server.app.pane_closes.all().wait_for_all();
            assert_eq!(crate::platform::process_running(pid), survives);
        }
    }

    #[tokio::test]
    async fn the_key_in_another_tab_moves_the_popup_there() {
        let mut fixture = two_clients_with(RUNS);
        let pid = open_program(&mut fixture.server, 31).await;

        press(&mut fixture.server, 32);

        assert!(fixture.server.app.state.popup_pane.is_some());
        assert_eq!(popup_pid(&fixture.server), pid);
        assert_eq!(
            fixture.server.popup_owner_tab_id,
            Some(fixture.second_tab_id.clone())
        );
    }

    #[tokio::test]
    async fn a_window_learns_which_command_opened_the_popup() {
        let mut fixture = two_clients_with(RUNS);
        let server = &mut fixture.server;
        let (control, _render) = connect_matching_test_shell(server, 40);
        let initial = client_shell_snapshot(&control);
        assert_eq!(initial.popup_command_id, None);
        let command_id = &initial.commands[0].command_id;

        open_program(server, 31).await;
        server.render_and_stream();
        let opened = client_shell_snapshot(&control);
        assert_eq!(opened.popup_command_id.as_ref(), Some(command_id));

        press(server, 31);
        server.render_and_stream();
        assert_eq!(client_shell_snapshot(&control).popup_command_id, None);
    }

    /// Fork issue 712.
    #[tokio::test]
    async fn the_text_of_the_open_popup_is_read_and_scrolled_as_a_panes() {
        use crate::api::schema::{PaneScrollParams, PaneSelectionReadParams, PaneTextPoint};
        let mut fixture = two_clients_with("seq 1 200; exec sleep 600");
        let server = &mut fixture.server;
        open_program(server, 31).await;
        let popup = server.app.state.popup_pane.as_ref().unwrap();
        let id = popup.terminal_id.to_string();
        let runtime = server
            .app
            .terminal_runtimes
            .get(&popup.terminal_id)
            .unwrap();
        for _ in 0..200 {
            if runtime.scroll_metrics().unwrap().max_offset_from_bottom > 50 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let scroll = |server: &mut HeadlessServer| {
            let params = PaneScrollParams {
                pane_id: id.clone(),
                offset_from_bottom: 7,
            };
            client_request(server, 31, Method::PaneScroll(params))
        };
        let read = |server: &mut HeadlessServer| {
            let at = |col| PaneTextPoint { row: 1, col };
            let params = PaneSelectionReadParams {
                pane_id: id.clone(),
                anchor: at(0),
                cursor: at(9),
                content_revision: None,
            };
            client_request(server, 31, Method::PaneSelectionRead(params))
        };
        let answer = scroll(server);
        assert!(answer.contains("\"type\":\"ok\""), "{answer}");
        let popup = &server.app.state.popup_pane.as_ref().unwrap().terminal_id;
        let metrics = server
            .app
            .terminal_runtimes
            .get(popup)
            .unwrap()
            .scroll_metrics();
        assert_eq!(metrics.unwrap().offset_from_bottom, 7);
        let answer = read(server);
        assert!(answer.contains("\"text\":\"2\""), "{answer}");

        press(server, 31);
        assert!(server.app.state.hidden_popup.is_some());
        for answer in [read(server), scroll(server)] {
            assert!(answer.contains("pane_not_found"), "hidden: {answer}");
        }
    }

    #[tokio::test]
    async fn only_a_window_that_asks_gets_the_popups_row() {
        let mut fixture = two_clients_with(RUNS);
        let server = &mut fixture.server;
        open_program(server, 31).await;
        let id = {
            let popup = server.app.state.popup_pane.as_ref().unwrap();
            popup.terminal_id.to_string()
        };
        let (_control, render) = connect_matching_test_shell(server, 40);
        let rows = |server: &mut HeadlessServer, asks| {
            let client = server.clients.get_mut(&40).unwrap();
            client.shell_popup_pane = asks;
            client.render_state.request_recompute();
            server.render_and_stream();
            let surface = recv_pane_surface(&render, "the popup");
            assert_eq!(surface.popup.unwrap().terminal_id, id);
            let own = surface.panes.iter().filter(|pane| pane.pane_id == id);
            own.count()
        };
        assert_eq!(rows(server, false), 0);
        assert_eq!(rows(server, true), 1);
    }

    #[tokio::test]
    async fn a_live_handoff_waits_for_a_hidden_popup_and_ends_the_spare() {
        let mut fixture = two_clients_with(RUNS);
        let server = &mut fixture.server;
        open_program(server, 31).await;
        press(server, 31);
        let refusal = |server: &mut HeadlessServer| {
            let refused = server.perform_live_handoff(Default::default());
            assert!(!server.handoff_in_progress);
            assert!(server.app.state.hidden_popup.is_some());
            refused.expect_err("refused").to_string()
        };
        let text = refusal(server);
        assert!(text.contains("a hidden terminal is open (sleep)"), "{text}");
        assert!(text.contains("popup close --hidden"), "{text}");
        end_program(server).await;
        let text = refusal(server);
        assert!(
            text.contains("a hidden terminal is open (finished)"),
            "{text}"
        );
        assert!(server.app.close_hidden_popup());

        // A handoff past the refusals, to a program that is not there.
        let spare = server.app.start_test_spare("exec sleep 600");
        let failed = server.perform_live_handoff(crate::api::schema::ServerLiveHandoffParams {
            import_exe: Some("/nonexistent/herdr".into()),
            ..Default::default()
        });
        assert!(failed.is_err());
        assert!(server.app.spare.is_none());
        assert!(!crate::platform::process_running(spare));
    }

    #[tokio::test]
    async fn what_nobody_sees_draws_nothing() {
        let mut fixture = two_clients_with(RUNS);
        let server = &mut fixture.server;
        server.app.start_test_spare("exec sleep 600");
        open_program(server, 31).await;
        let popup = server.app.state.popup_pane.as_ref().unwrap().pane_id;
        let visible = |server: &HeadlessServer, pane_id| {
            server.pty_sources_visible_to_any_render_target(&HashSet::from([pane_id]))
        };
        assert!(visible(server, popup));
        press(server, 31);
        assert!(!visible(server, popup), "hidden");
        let spare = server.app.spare_pane().expect("a spare");
        assert!(!visible(server, spare), "asleep");
    }

    #[tokio::test]
    async fn a_press_whose_target_is_gone_leaves_the_popup_as_it_is() {
        let mut fixture = two_clients_with(RUNS);
        let server = &mut fixture.server;
        let pid = open_program(server, 31).await;
        let command_id = server.app.popup_command_id().expect("its key").to_owned();

        let response = client_request(
            server,
            32,
            Method::CommandInvoke(crate::api::schema::CommandInvokeParams {
                command_id,
                workspace_id: None,
                tab_id: None,
                pane_id: Some("w9:p9".into()),
                selection: None,
            }),
        );

        assert!(response.contains("pane_not_found"), "{response}");
        assert!(server.app.state.popup_pane.is_some());
        assert_eq!(server.popup_owner_tab_id, Some(fixture.first_tab_id));
        assert_eq!(popup_pid(server), pid);
    }

    #[tokio::test]
    async fn popup_close_ends_a_hidden_program_only_when_told_to() {
        let mut fixture = two_clients_with(RUNS);
        let server = &mut fixture.server;
        let close = |server: &mut HeadlessServer| {
            public_request(server, Method::PopupClose(Default::default()))
        };
        let close_hidden = |server: &mut HeadlessServer| {
            public_request(server, Method::PopupCloseHidden(Default::default()))
        };
        let open = open_program(server, 31).await;
        assert!(close_hidden(server).contains("popup_not_open"));
        assert!(crate::platform::process_running(open));
        press(server, 31);

        let refused = close(server);

        assert!(refused.contains("popup_busy"), "{refused}");
        assert!(refused.contains("sleep runs in the hidden"), "{refused}");
        assert!(refused.contains("popup close --hidden"), "{refused}");
        assert!(crate::platform::process_running(open));
        assert!(close_hidden(server).contains("\"result\""));
        assert!(server.app.state.hidden_popup.is_none());
        assert!(!crate::platform::process_running(open));

        let done = open_program(server, 31).await;
        press(server, 31);
        end_program(server).await;
        assert!(close(server).contains("\"result\""));
        assert!(!crate::platform::process_running(done));
        assert!(close(server).contains("popup_not_open"));
    }

    #[tokio::test]
    async fn hiding_a_popup_releases_the_mouse_button_held_in_it() {
        let mut fixture = two_clients_with(RUNS);
        let server = &mut fixture.server;
        let (runtime, mut input) =
            crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
                80,
                24,
                0,
                b"\x1b[?1000h\x1b[?1006h",
                16,
            );
        // No pid to look at, so the key hides it.
        let (_, terminal_id) = server.app.install_test_popup_runtime(runtime);
        let id = server.app.client_shell_command_manifest()[0]
            .command_id
            .clone();
        server.app.state.popup_pane.as_mut().unwrap().command =
            server.app.resolve_client_shell_command(&id);
        server.popup_owner_tab_id = Some(fixture.first_tab_id.clone());
        server.handle_server_event(ServerEvent::ClientShellPopupInput {
            client_id: 31,
            terminal_id: terminal_id.to_string(),
            events: vec![crate::protocol::ClientPaneInputEvent::Mouse {
                kind: crate::protocol::ClientMouseKind::Down(
                    crate::protocol::ClientMouseButton::Left,
                ),
                position: crate::protocol::ClientMousePosition::Cell { column: 2, row: 1 },
                geometry: None,
                modifiers: 0,
                lines: 1,
            }],
        });
        assert_eq!(&input.try_recv().unwrap()[..], b"\x1b[<0;3;2M");

        press(server, 31);

        assert!(server.app.state.hidden_popup.is_some());
        assert_eq!(&input.try_recv().expect("the release")[..], b"\x1b[<0;3;2m");
        press(server, 31);
        press(server, 31);
        assert!(input.try_recv().is_err(), "released once");
    }

    #[tokio::test]
    async fn the_spare_rings_no_bell_and_writes_no_clipboard() {
        let mut fixture = two_clients_with(RUNS);
        let server = &mut fixture.server;
        let (control, _render) = connect_matching_test_shell(server, 40);
        server.foreground_client_id = Some(40);
        server.app.start_test_spare("exec sleep 600");
        let spare = server.app.spare_pane().expect("a spare");
        let pane = crate::layout::PaneId::alloc();

        for (pane_id, count) in [(spare, 1), (pane, 2)] {
            server.handle_internal_event_with_forwarding(AppEvent::TerminalBell { pane_id, count });
            server.handle_internal_event_with_forwarding(AppEvent::ClipboardWrite {
                content: vec![b'x'; count as usize],
                source_pane: Some(pane_id),
            });
        }

        let mut arrived = Vec::new();
        while let Ok(message) = control.recv_timeout(Duration::from_millis(200)) {
            match read_server_message(message) {
                ServerMessage::TerminalBell { count } => arrived.push(format!("bell {count}")),
                ServerMessage::Clipboard { data } => arrived.push(data),
                _ => {}
            }
        }
        assert_eq!(arrived, ["bell 2", "eHg="]);
    }
}
