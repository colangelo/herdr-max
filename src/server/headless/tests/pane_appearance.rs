//! A retained row patch paints a pane the way the full renderer does (fork
//! issue 554).

use super::*;
use ratatui::style::Color;

const SCREEN: &[u8] = b"plain \x1b[31mred\x1b[0m \x1b[44mblue bg\x1b[0m \x1b[7mreversed\x1b[0m";
const UPDATE: &[u8] =
    b"\x1b[2;1Hnew \x1b[32mgreen\x1b[0m \x1b[45mpink bg\x1b[0m \x1b[7mreversed\x1b[0m \x1b[4mline\x1b[0m";

/// Two panes side by side; the returned one is focused, the other is not.
fn two_pane_server(
    appearance: crate::app::state::PaneAppearance,
) -> (HeadlessServer, [crate::layout::PaneId; 2]) {
    let mut server = test_headless_server();
    let mut workspace = crate::workspace::Workspace::test_new("appearance");
    let first = workspace.focused_pane_id().expect("first pane");
    let second = workspace.test_split(ratatui::layout::Direction::Horizontal);
    for pane in [first, second] {
        workspace.insert_test_runtime(
            pane,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(40, 23, SCREEN),
        );
    }
    let focused = workspace.focused_pane_id().expect("focused pane");
    let other = if focused == first { second } else { first };
    server.app.state.workspaces = vec![workspace];
    server.app.state.active = Some(0);
    server.app.state.selected = 0;
    server.app.state.mode = crate::app::Mode::Terminal;
    server.app.state.pane_appearance = appearance;
    (server, [focused, other])
}

fn baseline(server: &HeadlessServer) -> crate::protocol::PaneSurfaceFrame {
    server.clients[&1]
        .render_state
        .last_pane_surface()
        .expect("committed surface")
        .clone()
}

#[tokio::test]
async fn retained_rows_look_like_the_full_renderer_drew_them() {
    let plain = crate::app::state::PaneAppearance::default();
    let tinted = crate::app::state::PaneAppearance {
        active_bg: Some(Color::Rgb(0, 0, 0)),
        inactive_bg: Some(Color::Rgb(12, 12, 12)),
        ..plain
    };
    let cases = [
        ("plain", plain),
        ("tint", tinted),
        (
            "tint and fade",
            crate::app::state::PaneAppearance {
                inactive_dim: 20,
                ..tinted
            },
        ),
        (
            "faint",
            crate::app::state::PaneAppearance {
                dim_inactive: true,
                ..plain
            },
        ),
    ];
    for (name, appearance) in cases {
        let (mut server, panes) = two_pane_server(appearance);
        let (_control, render) = connect_matching_test_shell(&mut server, 1);
        server.render_and_stream();
        let _ = render.recv().expect("first surface");
        let before = baseline(&server);
        assert_eq!(before.panes.len(), 2, "{name}: both panes are drawn");

        for pane in panes {
            write_shared_test_pane(&mut server, pane, UPDATE);
        }
        assert!(
            server.render_retained_pane_surface_and_stream(&HashSet::from(panes)),
            "{name}: the update takes the retained path"
        );
        let _ = render.recv().expect("row patch");
        let retained = baseline(&server);
        assert_ne!(
            before.frame.cells, retained.frame.cells,
            "{name}: the update is visible"
        );

        server.clients.get_mut(&1).unwrap().request_recompute();
        server.render_and_stream();
        let full = baseline(&server);
        let differing = retained
            .frame
            .cells
            .iter()
            .zip(&full.frame.cells)
            .filter(|(retained, full)| retained != full)
            .count();
        assert_eq!(differing, 0, "{name}: cells that a full redraw changes");
        shutdown_test_runtimes(&mut server);
    }
}

#[tokio::test]
async fn an_unchanged_styled_row_is_not_sent_again() {
    let (mut server, panes) = two_pane_server(crate::app::state::PaneAppearance {
        inactive_bg: Some(Color::Rgb(12, 12, 12)),
        inactive_dim: 20,
        ..Default::default()
    });
    let (_control, render) = connect_matching_test_shell(&mut server, 1);
    server.render_and_stream();
    let _ = render.recv().expect("first surface");

    // One new character on a row the program rewrites in full.
    let mut rewrite = b"\x1b[H".to_vec();
    rewrite.extend_from_slice(SCREEN);
    rewrite.extend_from_slice(b"!");
    write_shared_test_pane(&mut server, panes[1], &rewrite);
    assert!(server.render_retained_pane_surface_and_stream(&HashSet::from([panes[1]])));
    let patch = recv_pane_surface_patch(&render, "row patch");
    let sent: usize = patch.rows.iter().map(|row| row.cells.len()).sum();
    assert!(
        sent <= 2,
        "only the changed cell and its neighbour, not {sent}"
    );
    shutdown_test_runtimes(&mut server);
}

/// Fork issue 592: with the same screen in both panes, only the zero space
/// shows them alike.
#[tokio::test]
async fn the_panes_of_the_zero_space_keep_their_colours() {
    for (name, pinned, alike) in [
        ("mon", true, true),
        ("mon", false, false),
        ("other", true, false),
    ] {
        let (mut server, panes) = two_pane_server(crate::app::state::PaneAppearance {
            inactive_bg: Some(Color::Rgb(12, 12, 12)),
            dim_inactive: true,
            inactive_dim: 20,
            ..Default::default()
        });
        server.app.state.sidebar_spaces.zero = Some("mon".into());
        server.app.state.workspaces[0].custom_name = Some(name.into());
        server.app.state.workspaces[0].pin_order = pinned.then_some(1);
        let (_control, render) = connect_matching_test_shell(&mut server, 1);
        server.render_and_stream();
        let _ = render.recv().expect("first surface");
        for retained in [false, true] {
            if retained {
                for pane in panes {
                    write_shared_test_pane(&mut server, pane, UPDATE);
                }
                assert!(server.render_retained_pane_surface_and_stream(&HashSet::from(panes)));
            }
            let surface = baseline(&server);
            let looks = |pane: &crate::protocol::PaneSurfacePane| {
                let area = pane.inner_rect;
                (0..2)
                    .flat_map(|row| (0..30).map(move |column| (row, column)))
                    .map(|(row, column)| {
                        let at = usize::from(area.y + row) * usize::from(surface.frame.width)
                            + usize::from(area.x + column);
                        let cell = &surface.frame.cells[at];
                        (cell.symbol.clone(), cell.fg, cell.bg, cell.modifier)
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                looks(&surface.panes[0]) == looks(&surface.panes[1]),
                alike,
                "{name} pinned={pinned} retained={retained}"
            );
        }
        shutdown_test_runtimes(&mut server);
    }
}
