//! Marking and copying text of the popup terminal (fork issue 712).

use super::*;
use crate::api::schema::{Method, PaneSelectionReadParams, PaneTextPoint, ResponseResult};

const POPUP: &str = "terminal-popup";
const LEFT: MouseButton = MouseButton::Left;

/// A shell in the popup, 10 lines of history above its 3 rows, at `offset` from the bottom.
fn popup(revision: u64, offset: u64) -> PaneSurfaceFrame {
    let mut surface = surface_with_popup();
    surface.surface_revision = revision;
    surface.popup.as_mut().unwrap().mouse_reporting = false;
    let mut row = surface.panes[0].clone();
    row.pane_id = POPUP.into();
    row.content_revision = 2;
    row.focused = false;
    row.mouse_reporting = false;
    row.alternate_screen_active = false;
    row.inner_rect = crate::protocol::SurfaceRect {
        x: 0,
        y: 0,
        width: 9,
        height: 3,
    };
    row.scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: offset,
        max_offset_from_bottom: 10,
        viewport_rows: 3,
    });
    surface.panes.push(row);
    surface
}

fn window(change: impl FnOnce(&mut Config, &mut PaneSurfaceFrame)) -> ClientShellState {
    let mut config = Config::default();
    let mut surface = popup(2, 0);
    change(&mut config, &mut surface);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface);
    state.compose(106, 20).expect("frame");
    state
}

fn shell() -> ClientShellState {
    window(|_, _| {})
}

fn mouse(
    state: &mut ClientShellState,
    kind: MouseEventKind,
    col: u16,
    row: u16,
) -> ClientShellInput {
    let inner = state.hits.popup.as_ref().expect("a popup").inner_rect;
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind,
        column: inner.x + col,
        row: inner.y + row,
        modifiers: KeyModifiers::empty(),
    })])
}

fn key(state: &mut ClientShellState, code: KeyCode, modifiers: KeyModifiers) -> ClientShellInput {
    let key = crate::input::TerminalKey::new(code, modifiers);
    state.handle_raw_events(vec![RawInputEvent::Key(key)])
}

fn char(state: &mut ClientShellState, ch: char) -> ClientShellInput {
    key(state, KeyCode::Char(ch), KeyModifiers::empty())
}

fn prefix(state: &mut ClientShellState) -> ClientShellInput {
    key(state, KeyCode::Char('b'), KeyModifiers::CONTROL)
}

/// The keys that went into the popup's program.
fn typed(input: &ClientShellInput) -> usize {
    let events = input.requests.iter().map(|request| match request {
        ClientMessage::ClientShellPopupInput { events, .. } => events.len(),
        other => panic!("not for the popup: {other:?}"),
    });
    events.sum()
}

fn requests(input: &ClientShellInput) -> Vec<&crate::api::schema::Request> {
    let requests = input.actions.iter().filter_map(|action| match action {
        ClientShellAction::Endpoint { request, .. } => Some(&**request),
        _ => None,
    });
    requests.collect()
}

fn read(input: &ClientShellInput) -> &PaneSelectionReadParams {
    match requests(input)[..] {
        [request] => match &request.method {
            Method::PaneSelectionRead(params) => params,
            other => panic!("{other:?}"),
        },
        ref other => panic!("{other:?}"),
    }
}

fn answer(
    state: &mut ClientShellState,
    input: &ClientShellInput,
    text: &str,
) -> Vec<ClientShellAction> {
    let id = requests(input)[0].id.clone();
    let result = ResponseResult::PaneSelection {
        pane_id: POPUP.into(),
        text: text.into(),
    };
    state.handle_endpoint_result("boot-1", &id, Ok(result)).1
}

#[test]
fn the_popups_row_is_no_pane() {
    let state = shell();
    let ids = |panes: &[crate::protocol::PaneSurfacePane]| {
        panes
            .iter()
            .map(|pane| pane.pane_id.clone())
            .collect::<Vec<_>>()
    };
    let surface = state.pane_surface.as_ref().unwrap();
    assert_eq!(ids(&surface.panes), ["pane_1"]);
    assert_eq!(state.hits.panes.len(), 1);
    assert_eq!(
        state
            .hits
            .popup
            .as_ref()
            .unwrap()
            .scroll
            .unwrap()
            .max_offset_from_bottom,
        10
    );
}

#[test]
fn a_drag_marks_and_copies() {
    let mut state = shell();
    let plain = state.compose(106, 20).unwrap();
    assert!(mouse(&mut state, MouseEventKind::Down(LEFT), 0, 0)
        .requests
        .is_empty());
    mouse(&mut state, MouseEventKind::Drag(LEFT), 4, 1);
    let marked = state.compose(106, 20).unwrap();
    let inner = state.hits.popup.as_ref().unwrap().inner_rect;
    let cell = |frame: &crate::client::frame_output::ComposedFrame, x: u16, y: u16| {
        frame.frame.cells[usize::from(y) * 106 + usize::from(x)].clone()
    };
    assert_ne!(
        cell(&plain, inner.x + 6, inner.y),
        cell(&marked, inner.x + 6, inner.y)
    );
    assert_eq!(
        cell(&plain, inner.x + 6, inner.y + 2),
        cell(&marked, inner.x + 6, inner.y + 2)
    );

    // A new picture of the panes and of the same popup keeps it.
    let mut projected = state.snapshot.as_deref().unwrap().clone();
    projected.revision += 1;
    state.set_snapshot(Box::new(projected));
    let mut next = popup(3, 0);
    next.projection_revision += 1;
    state.set_pane_surface(next);
    state.compose(106, 20).unwrap();
    assert!(state.selection.is_some());

    let release = mouse(&mut state, MouseEventKind::Up(LEFT), 4, 1);
    let params = read(&release);
    assert_eq!(params.pane_id, POPUP);
    assert_eq!(params.anchor, PaneTextPoint { row: 10, col: 0 });
    assert_eq!(params.cursor, PaneTextPoint { row: 11, col: 4 });
    let copied = answer(&mut state, &release, "popup");
    assert!(matches!(&copied[..], [ClientShellAction::ClipboardWrite(text)] if text == b"popup"));
    assert!(state.finish_clipboard_write(true, std::time::Instant::now()));
    assert_eq!(state.copy_feedback_pane(), Some(inner));
}

#[test]
fn the_note_is_drawn_over_the_popup() {
    let mut state = window(|config, surface| {
        config.ui.toast.clipboard.position = crate::config::ToastClipboardPosition::Pane;
        let popup = surface.popup.as_mut().unwrap();
        popup.width = Some(crate::protocol::ClientShellPopupSize::Percent(100));
        popup.height = Some(crate::protocol::ClientShellPopupSize::Percent(100));
    });
    state.pending_copy_source = Some((POPUP.into(), ClientEndpointId::Local));
    assert!(state.finish_clipboard_write(true, std::time::Instant::now()));
    let frame = state.compose(106, 20).unwrap().frame;
    let text = frame
        .cells
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect::<String>();
    assert!(text.contains("copied to clipboard"));
}

#[test]
fn a_click_marks_nothing_and_a_double_click_the_word() {
    let mut state = shell();
    mouse(&mut state, MouseEventKind::Down(LEFT), 1, 0);
    let release = mouse(&mut state, MouseEventKind::Up(LEFT), 1, 0);
    assert!(release.actions.is_empty() && state.selection.is_none());

    let second = mouse(&mut state, MouseEventKind::Down(LEFT), 1, 0);
    let row = read(&second);
    assert_eq!((row.pane_id.as_str(), row.anchor.row), (POPUP, 10));
    assert_eq!(row.content_revision, Some(2));
    assert!(answer(&mut state, &second, "popup live").is_empty());
    let release = mouse(&mut state, MouseEventKind::Up(LEFT), 1, 0);
    let word = read(&release);
    assert_eq!((word.anchor.col, word.cursor.col), (0, 4));
}

#[test]
fn the_wheel_and_the_edge_scroll_during_a_mark() {
    let mut state = shell();
    mouse(&mut state, MouseEventKind::Down(LEFT), 0, 1);
    mouse(&mut state, MouseEventKind::Drag(LEFT), 3, 1);
    let scrolled = mouse(&mut state, MouseEventKind::ScrollUp, 3, 1);
    let [request] = requests(&scrolled)[..] else {
        panic!("one scroll");
    };
    assert!(matches!(&request.method, Method::PaneScroll(params)
        if params.pane_id == POPUP && params.offset_from_bottom == 1));
    let id = request.id.clone();
    let (error, _) = state.handle_endpoint_result("boot-1", &id, Ok(ResponseResult::Ok {}));
    assert!(!error && state.endpoint_error.is_none());

    // Above the popup, over the pane: still this mark.
    let inner = state.hits.popup.as_ref().unwrap().inner_rect;
    let above = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Drag(LEFT),
        column: inner.x,
        row: inner.y - 1,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(above.requests.is_empty());
    assert!(state.selection_autoscroll.is_some());

    // Without a mark the wheel is the popup's, as before.
    let mut state = shell();
    assert_eq!(typed(&mouse(&mut state, MouseEventKind::ScrollUp, 3, 1)), 1);
}

#[test]
fn a_program_that_takes_the_mouse_gets_it() {
    let mut state = window(|_, surface| surface.popup.as_mut().unwrap().mouse_reporting = true);
    for kind in [
        MouseEventKind::Down(LEFT),
        MouseEventKind::Drag(LEFT),
        MouseEventKind::Up(LEFT),
    ] {
        assert_eq!(typed(&mouse(&mut state, kind, 2, 1)), 1, "{kind:?}");
    }
    assert!(state.selection.is_none());
}

#[test]
fn a_kept_mark_is_taken_by_the_copy_key_and_dropped_by_another() {
    for (copy, taken) in [(true, 0), (false, 1)] {
        let mut state = window(|config, _| config.ui.copy_on_select = false);
        mouse(&mut state, MouseEventKind::Down(LEFT), 0, 0);
        mouse(&mut state, MouseEventKind::Drag(LEFT), 4, 0);
        let release = mouse(&mut state, MouseEventKind::Up(LEFT), 4, 0);
        assert!(release.actions.is_empty() && state.selection.is_some());
        let modifiers = if copy {
            KeyModifiers::CONTROL
        } else {
            KeyModifiers::empty()
        };
        let input = key(&mut state, KeyCode::Char('c'), modifiers);
        assert_eq!(typed(&input), taken);
        assert_eq!(requests(&input).len(), 1 - taken);
        assert!(state.selection.is_none());
    }
}

#[test]
fn copy_mode_works_over_the_popup() {
    let mut state = shell();
    assert_eq!(typed(&prefix(&mut state)), 0);
    assert_eq!(state.mode, ClientShellMode::Prefix);
    assert!(state.holds_rows());
    assert_eq!(typed(&char(&mut state, '[')), 0);
    assert_eq!(state.mode, ClientShellMode::Copy);
    let copy_mode = state.copy_mode.as_ref().expect("copy mode");
    assert_eq!(copy_mode.pane_id, POPUP);
    // On the popup's cursor, not on the pane's.
    assert_eq!(copy_mode.cursor, PaneTextPoint { row: 11, col: 2 });
    let frame = state.compose(106, 20).unwrap().frame;
    assert!(frame.cursor.is_none());

    // Its keys, typed text and a paste stay out of the shell.
    for ch in ['0', 'v', 'l', 'l'] {
        assert_eq!(typed(&char(&mut state, ch)), 0);
    }
    let paste = state.handle_raw_events(vec![RawInputEvent::Paste("rm x".into())]);
    assert!(paste.requests.is_empty());
    assert!(state.clipboard_image_target().is_none());
    let copied = key(&mut state, KeyCode::Enter, KeyModifiers::empty());
    let Some(Method::PaneSelectionRead(params)) =
        requests(&copied).first().map(|request| &request.method)
    else {
        panic!("a copy");
    };
    assert_eq!(params.pane_id, POPUP);
    assert_eq!((params.anchor.col, params.cursor.col), (0, 2));
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert_eq!(typed(&char(&mut state, 'x')), 1);
}

#[test]
fn search_in_copy_mode_takes_typed_and_pasted_text() {
    let mut state = shell();
    prefix(&mut state);
    char(&mut state, '[');
    char(&mut state, '/');
    assert!(state.modal_paste_target_active());
    let paste = state.handle_raw_events(vec![RawInputEvent::Paste("live".into())]);
    assert!(paste.requests.is_empty());
    let search = key(&mut state, KeyCode::Enter, KeyModifiers::empty());
    assert!(
        matches!(&requests(&search)[0].method, Method::PaneCopySearch(params)
        if params.pane_id == POPUP && params.query == "live" && params.content_revision == 2)
    );
}

#[test]
fn a_key_after_the_prefix_that_copies_nothing_is_the_shells() {
    let mut state = shell();
    prefix(&mut state);
    let input = char(&mut state, 'x');
    // The prefix with its release, then the key.
    assert_eq!(typed(&input), 3);
    assert_eq!(state.mode, ClientShellMode::Terminal);

    prefix(&mut state);
    assert_eq!(typed(&prefix(&mut state)), 1, "twice sends one");
    prefix(&mut state);
    assert_eq!(
        typed(&key(&mut state, KeyCode::Esc, KeyModifiers::empty())),
        0
    );
    assert_eq!(typed(&char(&mut state, 'x')), 1, "and nothing waits");
}

#[test]
fn a_full_screen_program_and_an_older_server_get_every_key() {
    let programs = [
        window(|_, surface| surface.panes[1].alternate_screen_active = true),
        window(|_, surface| {
            surface.panes.pop();
        }),
    ];
    for mut state in programs {
        assert_eq!(typed(&prefix(&mut state)), 1);
        assert_eq!(typed(&char(&mut state, '[')), 1);
        assert_eq!(state.mode, ClientShellMode::Terminal);
    }
    let mut old = window(|_, surface| {
        surface.panes.pop();
    });
    assert_eq!(typed(&mouse(&mut old, MouseEventKind::Down(LEFT), 0, 0)), 1);
    assert!(old.selection.is_none());
}

#[test]
fn the_end_of_the_popup_ends_what_was_read_in_it() {
    let mut state = shell();
    prefix(&mut state);
    char(&mut state, '[');
    char(&mut state, 'v');
    let mut closed = surface();
    closed.surface_revision = 3;
    state.set_pane_surface(closed);
    state.compose(106, 20).unwrap();
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.copy_mode.is_none() && state.selection.is_none() && state.popup_pane.is_none());
    assert!(matches!(
        &char(&mut state, 'x').requests[..],
        [ClientMessage::ClientShellPaneInput { .. }]
    ));
}

#[test]
fn scroll_to_bottom_brings_the_popup_down() {
    let mut state = window(|config, surface| {
        config.keys.scroll_to_bottom =
            toml::from_str::<Config>("[keys]\nscroll_to_bottom = \"alt+e\"")
                .unwrap()
                .keys
                .scroll_to_bottom;
        *surface = popup(2, 4);
    });
    let input = key(&mut state, KeyCode::Char('e'), KeyModifiers::ALT);
    assert_eq!(typed(&input), 0);
    assert!(
        matches!(&requests(&input)[0].method, Method::PaneScroll(params)
        if params.pane_id == POPUP && params.offset_from_bottom == 0)
    );
}
