//! A wheel step draws the pane it moved and nothing else (fork issue 668).

use super::*;
use crate::protocol::{ClientMouseKind, ClientPaneInputEvent};

fn mouse(kind: ClientMouseKind) -> ClientPaneInputEvent {
    ClientPaneInputEvent::Mouse {
        kind,
        position: crate::protocol::ClientMousePosition::Cell { column: 2, row: 1 },
        geometry: None,
        modifiers: 0,
        lines: 3,
    }
}

fn shown(server: &HeadlessServer, client_id: u64) -> protocol::PaneSurfaceFrame {
    let surface = server.clients[&client_id].render_state.last_pane_surface();
    surface.expect("committed surface").clone()
}

#[tokio::test]
async fn a_wheel_step_draws_only_the_pane_it_moved() {
    let mut server = test_headless_server();
    let mut workspace = crate::workspace::Workspace::test_new("wheel");
    let pane = workspace.focused_pane_id().expect("focused pane");
    let mut lines = b"first\r\n".to_vec();
    for line in 1..200 {
        lines
            .extend_from_slice(format!("line {line} \x1b[3{}mred\x1b[0m\r\n", line % 8).as_bytes());
    }
    let (runtime, _input) =
        crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
            80, 23, 1_000_000, &lines, 4,
        );
    workspace.insert_test_runtime(pane, runtime);
    server.app.state.workspaces = vec![workspace];
    server.app.state.active = Some(0);
    server.app.state.selected = 0;
    server.app.state.mode = crate::app::Mode::Terminal;
    let pane_id = server.app.public_pane_id(0, pane).unwrap();
    let (_control_1, render_1) = connect_matching_test_shell(&mut server, 1);
    let (_control_2, render_2) = connect_matching_test_shell(&mut server, 2);
    let step = |server: &mut HeadlessServer, kind| {
        let events = vec![mouse(kind)];
        let pane_id = pane_id.clone();
        server.handle_server_event_with_render_impact(ServerEvent::ClientShellPaneInput {
            client_id: 1,
            pane_id,
            events,
        })
    };
    // The first step may also bring the window to the front.
    step(&mut server, ClientMouseKind::ScrollUp);
    server.app.render_dirty.take();
    server.render_and_stream();
    let _ = render_1.recv().expect("first surface");
    let _ = render_2.recv().expect("first surface");

    for (what, kind, offset) in [
        ("up", ClientMouseKind::ScrollUp, 6),
        ("down", ClientMouseKind::ScrollDown, 3),
        ("to the end", ClientMouseKind::ScrollDown, 0),
    ] {
        let before = shown(&server, 1);
        assert_eq!(step(&mut server, kind), RenderImpact::None, "{what}");
        let woken = server.app.render_notify.notified();
        let woken = tokio::time::timeout(Duration::from_secs(1), woken).await;
        assert!(woken.is_ok(), "{what}: the loop draws at once");
        let request = server.app.render_dirty.take();
        assert!(!request.generic, "{what}");
        assert_eq!(request.pty_sources, HashSet::from([pane]), "{what}");
        assert!(
            server.render_retained_pane_surface_and_stream(&request.pty_sources),
            "{what}: on the quick path"
        );
        let _ = render_1.recv().expect("rows");
        let _ = render_2.recv().expect("rows");
        let quick = [1, 2].map(|client| shown(&server, client));
        assert!(quick[0].frame.cells != before.frame.cells, "{what}: moved");
        let scroll = quick[0].panes[0].scroll.expect("scroll position");
        assert_eq!(scroll.offset_from_bottom, offset, "{what}");

        for client in [1, 2] {
            let client = server.clients.get_mut(&client).unwrap();
            client.request_recompute();
        }
        server.render_and_stream();
        let _ = render_1.recv();
        let _ = render_2.recv();
        for (quick, client) in quick.iter().zip([1, 2]) {
            let full = shown(&server, client);
            assert!(quick.frame == full.frame, "{what}: as drawn in full");
            assert_eq!(quick.panes, full.panes, "{what}");
        }
    }

    // At the end already: nothing moves, nothing is drawn.
    assert_eq!(
        step(&mut server, ClientMouseKind::ScrollDown),
        RenderImpact::None
    );
    assert!(!server.app.render_dirty.is_pending());
    shutdown_test_runtimes(&mut server);
}
