// Fork issue 557: a pane's scrollbar reaches every line, however short it is.
use super::*;

const ROW_PX: u32 = 20;
const HISTORY: usize = 20;

/// A pane of 5 rows with 20 rows of history, shown at the bottom.
fn small_pane() -> (ClientShellState, PaneHit, Rect) {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let mut pane_surface = surface();
    let pane = &mut pane_surface.panes[0];
    pane.rect.height = 5;
    pane.inner_rect.height = 5;
    pane.scrollbar_rect = Some(SurfaceRect {
        x: 3,
        y: 0,
        width: 1,
        height: 5,
    });
    pane.scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: HISTORY as u64,
        viewport_rows: 5,
    });
    state.set_pane_surface(pane_surface);
    state.compose(106, 20).expect("composed frame");
    let pane = state.hits.panes[0].clone();
    let track = pane.scrollbar_rect.expect("scrollbar track");
    (state, pane, track)
}

fn pixel_mouse(
    state: &mut ClientShellState,
    code: u8,
    column: u16,
    y: u32,
    end: char,
) -> ClientShellInput {
    let geometry =
        crate::input::mouse::HostGeometry::new(106, 20, 1060, 20 * ROW_PX).expect("host geometry");
    let x = u32::from(column) * 10 + 5;
    state.handle_pixel_mouse(format!("\x1b[<{code};{x};{y}{end}").as_bytes(), geometry)
}

fn cell_mouse(state: &mut ClientShellState, kind: MouseEventKind, column: u16, row: u16) {
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    })]);
}

#[test]
fn a_pixel_drag_reaches_every_line_of_a_short_scrollbar() {
    let (mut state, pane, track) = small_pane();
    let bottom = u32::from(track.y + track.height) * ROW_PX;
    let start = bottom - ROW_PX / 2;
    pixel_mouse(&mut state, 0, track.x, start, 'M');
    assert!(state.wants_host_pixels(), "the drag keeps pixel reports on");

    let mut reached = vec![0];
    for y in (1..start).rev() {
        pixel_mouse(&mut state, 32, track.x, y, 'M');
        // The throttle holds some sends back; the drag's own answer counts.
        if let Some(ClientChromeDrag::PaneScrollbar { last_sent_at, .. }) =
            state.chrome_drag.as_mut()
        {
            *last_sent_at = None;
        }
        let shown = state.pane_scroll_targets.get(&pane.pane_id).copied();
        reached.extend(shown.filter(|offset| reached.last() != Some(offset)));
    }
    assert_eq!(reached, (0..=HISTORY).collect::<Vec<_>>());

    // Back down to where it began, and released there.
    pixel_mouse(&mut state, 0, track.x, start, 'm');
    assert_eq!(state.pane_scroll_targets.get(&pane.pane_id), Some(&0));
    assert!(state.chrome_drag.is_none());
}

#[test]
fn a_drag_that_began_with_cell_reports_goes_on_from_the_shown_line() {
    let (mut state, pane, track) = small_pane();
    cell_mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        track.x,
        track.y + track.height - 1,
    );
    let from = u32::from(track.y + track.height) * ROW_PX - 3;
    pixel_mouse(&mut state, 32, track.x, from, 'M');
    assert_eq!(
        state.pane_scroll_targets.get(&pane.pane_id),
        Some(&0),
        "the first pixel report moves nothing"
    );
    pixel_mouse(&mut state, 0, track.x, from - ROW_PX / 5, 'm');
    assert_eq!(
        state.pane_scroll_targets.get(&pane.pane_id),
        Some(&1),
        "a fifth of a row is one line here"
    );
}

#[test]
fn the_shell_wants_pixels_only_on_a_pane_scrollbar() {
    let (mut state, _, track) = small_pane();
    assert!(!state.wants_host_pixels());
    cell_mouse(&mut state, MouseEventKind::Moved, track.x, track.y + 1);
    assert!(state.wants_host_pixels());

    // A cell report from before the switch, read as pixels.
    pixel_mouse_at(&mut state, 35, u32::from(track.x), u32::from(track.y + 1));
    assert!(state.wants_host_pixels(), "not a jump to the top left");

    let row_two = u32::from(track.y + 2) * ROW_PX + 5;
    pixel_mouse(&mut state, 35, track.x + 20, row_two, 'M');
    assert!(!state.wants_host_pixels(), "the pointer left the scrollbar");
}

fn pixel_mouse_at(state: &mut ClientShellState, code: u8, x: u32, y: u32) {
    let geometry =
        crate::input::mouse::HostGeometry::new(106, 20, 1060, 20 * ROW_PX).expect("host geometry");
    state.handle_pixel_mouse(format!("\x1b[<{code};{x};{y}M").as_bytes(), geometry);
}
