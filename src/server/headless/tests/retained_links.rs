//! A changed line with a link on it takes the quick path, and shows what the
//! full renderer would show (fork issue 665).

use super::*;

const SCREEN: &str = "\x1b[H<A>one two</>  <B>界x</>\r\nplain\r\n<A>again</>";

fn screen(text: &str) -> Vec<u8> {
    text.replace("</>", "\x1b]8;;\x1b\\")
        .replace("<A>", "\x1b]8;;https://a.example\x1b\\")
        .replace("<B>", "\x1b]8;id=7;https://b.example/?q=1\x1b\\")
        .replace("<C>", "\x1b]8;;https://c.example\x1b\\")
        .into_bytes()
}

/// Every cell with the target it leads to: two frames may number them in
/// another order.
fn shown(server: &HeadlessServer) -> Vec<(protocol::CellData, Option<String>)> {
    let surface = server.clients[&1].render_state.last_pane_surface();
    let frame = &surface.expect("committed surface").frame;
    let target = |index: u32| frame.hyperlinks[index as usize].clone();
    let cells = frame.cells.iter().map(|cell| {
        let link = cell.hyperlink.map(target);
        let mut cell = cell.clone();
        cell.hyperlink = None;
        // The second half of a wide character, which nobody draws.
        if cell.symbol.is_empty() {
            cell.symbol.push(' ');
        }
        (cell, link)
    });
    cells.collect()
}

fn linked(shown: &[(protocol::CellData, Option<String>)], target: &str) -> String {
    let cells = shown.iter();
    cells
        .filter(|(_, link)| link.as_deref() == Some(target))
        .map(|(cell, _)| cell.symbol.as_str())
        .collect()
}

#[tokio::test]
async fn a_changed_line_with_links_looks_like_the_full_renderer_drew_it() {
    let a = "https://a.example";
    let b = "https://b.example/?q=1";
    for (what, update, in_a, in_b) in [
        ("text beside", "\x1b[1;30Hkey", "one twoagain", "界x"),
        ("its text", "\x1b[1;1H<A>1ne 2wo</>", "1ne 2woagain", "界x"),
        ("its target", "\x1b[1;1H<B>one</>", " twoagain", "one界x"),
        ("no link any more", "\x1b[1;1Hone", " twoagain", "界x"),
        (
            "one more",
            "\x1b[2;1H<B>plain</>",
            "one twoagain",
            "界xplain",
        ),
        ("all on the line", "\x1b[1;1H\x1b[2K", "again", ""),
        (
            "wide to narrow",
            "\x1b[1;10H<B>yz</>",
            "one twoagain",
            "yzx",
        ),
        ("lines move", "\x1b[1;1H\x1b[M", "again", ""),
    ] {
        let (mut server, _control, render, pane) =
            retained_test_server_with_control(&screen(SCREEN));
        server.render_and_stream();
        let _ = render.recv().expect("first surface");

        write_shared_test_pane(&mut server, pane, &screen(update));
        assert!(
            server.render_retained_pane_surface_and_stream(&HashSet::from([pane])),
            "{what}: on the quick path"
        );
        let _ = render.recv().expect("row patch");
        let retained = shown(&server);
        assert_eq!(linked(&retained, a), in_a, "{what}");
        assert_eq!(linked(&retained, b), in_b, "{what}");

        server.clients.get_mut(&1).unwrap().request_recompute();
        server.render_and_stream();
        let full = shown(&server);
        let differing: Vec<_> = retained
            .iter()
            .zip(&full)
            .enumerate()
            .filter(|(_, (retained, full))| retained != full)
            .collect();
        assert!(
            differing.is_empty(),
            "{what}: not as drawn in full: {differing:?}"
        );
        shutdown_test_runtimes(&mut server);
    }
}

// The quick path cannot carry a new target: the window has no number for it.
#[tokio::test]
async fn a_link_the_window_does_not_know_takes_a_whole_frame_once() {
    let (mut server, _control, render, pane) = retained_test_server_with_control(&screen(SCREEN));
    server.render_and_stream();
    let _ = render.recv().expect("first surface");

    write_shared_test_pane(&mut server, pane, &screen("\x1b[2;1H<A>p</><C>lain</>"));
    assert!(!server.render_retained_pane_surface_and_stream(&HashSet::from([pane])));
    server.render_and_stream();
    let _ = render.recv().expect("whole frame");
    assert_eq!(linked(&shown(&server), "https://c.example"), "lain");

    write_shared_test_pane(&mut server, pane, &screen("\x1b[2;1H<A>p</><C>LAIN</>"));
    assert!(server.render_retained_pane_surface_and_stream(&HashSet::from([pane])));
    assert_eq!(linked(&shown(&server), "https://c.example"), "LAIN");
    shutdown_test_runtimes(&mut server);
}
