//! A step of the spinner sends the cells it moves instead of a whole frame
//! (fork issue 671), and the screen must look as if it were a whole frame.

use super::*;
use crate::config::SpacesGroupingConfig;

const SIZE: (u16, u16) = (140, 60);

fn window(grouping: SpacesGroupingConfig) -> ClientShellState {
    let mut state = list_cost::window(grouping, 15, false);
    let area = state.layout(SIZE.0, SIZE.1).pane_surface;
    let mut next = surface();
    next.surface_revision += 1;
    let snapshot = state.snapshot.as_deref().expect("snapshot");
    next.boot_id = snapshot.boot_id.clone();
    next.projection_revision = snapshot.revision;
    let line = "x".repeat(usize::from(area.width));
    let lines = vec![line.as_str(); usize::from(area.height)];
    next.frame = FrameData::from_ratatui_buffer(&Buffer::with_lines(lines), next.frame.cursor);
    state.set_pane_surface(next);
    let frame = state.compose(SIZE.0, SIZE.1).expect("frame").frame;
    assert!(frame.cells.last().is_some_and(|cell| cell.symbol == "x"));
    state
}

fn merged() -> ClientShellState {
    window(SpacesGroupingConfig::Merged)
}

fn notice(state: &mut ClientShellState) {
    state.visible_notification = Some(ClientVisibleNotification {
        endpoint_id: ClientEndpointId::Local,
        event: SemanticNotification {
            kind: SemanticNotificationKind::Custom,
            title: "notice".into(),
            body: None,
            sound: None,
            agent: None,
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            position: None,
        },
        deadline: None,
    });
}

/// Turns the spinner eleven times on two windows alike, one by steps and one by
/// whole frames; how many steps were enough.
fn steps((cols, rows): (u16, u16), scene: impl Fn() -> ClientShellState) -> usize {
    let (mut by_step, mut whole) = (scene(), scene());
    let mut shown = by_step.compose(cols, rows).expect("frame").frame;
    whole.compose(cols, rows).expect("frame");
    let mut enough = 0;
    for _ in 0..11 {
        for state in [&mut by_step, &mut whole] {
            state.config.spinner_frame = state.config.spinner_frame.wrapping_add(1);
        }
        let before = shown.clone();
        shown = match by_step.activity_step(&shown) {
            Some(step) => {
                let cells: usize = step.rows.iter().map(|row| row.cells.len()).sum();
                assert!(cells < 400, "{cells} cells for a spinner");
                enough += 1;
                apply_composed_surface_patch(&shown, step).expect("the step fits")
            }
            None => by_step.compose(cols, rows).expect("frame").frame,
        };
        assert!(shown != before, "the spinner turns");
        assert!(shown == whole.compose(cols, rows).expect("frame").frame);
        assert!(by_step.hits == whole.hits, "the same places take clicks");
    }
    enough
}

#[test]
fn steps_of_the_spinner_look_like_whole_frames() {
    assert_eq!(steps(SIZE, merged), 11);
    assert_eq!(steps(SIZE, || window(SpacesGroupingConfig::PerHost)), 11);
    let noticed = || {
        let mut state = merged();
        notice(&mut state);
        state
    };
    assert_eq!(steps(SIZE, noticed), 11, "the notice is over the panes");
}

// Next to the panes a mode bar, a search or a box may cover the tab bar or the
// sidebar: whole frames then.
#[test]
fn what_covers_the_chrome_stays() {
    for mode in [
        ClientShellMode::Prefix,
        ClientShellMode::Navigate,
        ClientShellMode::Resize,
    ] {
        let scene = || {
            let mut state = merged();
            state.mode = mode;
            state
        };
        assert_eq!(steps(SIZE, scene), 0, "a mode bar");
    }
    let searching = || {
        let mut state = merged();
        state.open_sidebar_search(&mut ClientShellInput::default());
        assert!(state.sidebar_search().is_some());
        state
    };
    assert_eq!(steps(SIZE, searching), 0);

    let mut state = merged();
    let frame = state.compose(SIZE.0, SIZE.1).expect("frame").frame;
    let spinner = spinner_cell(&mut state, &frame);
    state.compose(SIZE.0, SIZE.1);
    for cover in [
        |cell: &mut crate::protocol::CellData| cell.symbol = "#".into(),
        |cell: &mut crate::protocol::CellData| cell.bg ^= 1,
    ] {
        let mut covered = frame.clone();
        cover(&mut covered.cells[spinner]);
        state.config.spinner_frame += 1;
        assert!(state.activity_step(&covered).is_none());
        assert!(
            state.activity_step(&frame).is_none(),
            "only after a whole frame again"
        );
        state.config.spinner_frame -= 1;
        state.compose(SIZE.0, SIZE.1);
    }
}

/// The index of the first cell that a step changes.
fn spinner_cell(state: &mut ClientShellState, frame: &FrameData) -> usize {
    state.config.spinner_frame += 1;
    let step = state.activity_step(frame).expect("a step");
    let next = apply_composed_surface_patch(frame, step).expect("the step fits");
    state.config.spinner_frame -= 1;
    let mut cells = frame.cells.iter().zip(&next.cells);
    cells.position(|(old, new)| old != new).expect("a change")
}

// herdr can draw the caret itself, into the cell.
#[test]
fn a_caret_on_the_spinner_takes_a_whole_frame() {
    let mut state = merged();
    let mut frame = state.compose(SIZE.0, SIZE.1).expect("frame").frame;
    let spinner = spinner_cell(&mut state, &frame);
    for (beside, step) in [(0, false), (1, false), (40, true)] {
        state.compose(SIZE.0, SIZE.1);
        state.config.spinner_frame += 1;
        frame.cursor = Some(crate::protocol::CursorState {
            x: (spinner % usize::from(SIZE.0)) as u16 + beside,
            y: (spinner / usize::from(SIZE.0)) as u16,
            visible: true,
            shape: 2,
        });
        let patch = state.activity_step(&frame);
        assert_eq!(patch.is_some(), step, "{beside} cells beside it");
        assert!(patch.is_none_or(|patch| patch.cursor == frame.cursor));
        state.config.spinner_frame -= 1;
    }
}

// A click must find what the screen shows.
#[test]
fn a_row_that_moved_takes_a_whole_frame() {
    let mut state = merged();
    let frame = state.compose(SIZE.0, SIZE.1).expect("frame").frame;
    let agents = state.hits.endpoint_agents.clone();
    assert!(!agents.is_empty());
    state.sidebar_section_split = 0.3;
    state.config.spinner_frame += 1;
    assert!(state.activity_step(&frame).is_none());
    assert!(
        state.hits.endpoint_agents == agents,
        "until the frame is drawn"
    );
    assert!(
        state.activity_step(&frame).is_none(),
        "only after a whole frame again"
    );
}

#[test]
fn a_step_needs_the_frame_it_was_drawn_for() {
    let mut state = merged();
    state.compose(SIZE.0, SIZE.1).expect("frame");
    let mut other = merged().compose(SIZE.0, SIZE.1).expect("frame").frame;
    // As many cells, in another shape.
    (other.width, other.height) = (other.height, other.width);
    state.config.spinner_frame += 1;
    assert!(state.activity_step(&other).is_none());
    let frame = state.compose(SIZE.0, SIZE.1).expect("frame").frame;
    state.config.spinner_frame += 1;
    assert!(state.activity_step(&frame).is_some());

    // A frame that says why there are no panes has its own chrome.
    state.pane_surface = None;
    let frame = state.compose(SIZE.0, SIZE.1).expect("frame").frame;
    state.config.spinner_frame += 1;
    assert!(state.activity_step(&frame).is_none());
}

#[test]
fn the_window_moves_the_spinner_and_keeps_the_rest_of_the_screen() {
    let mut client = crate::client::state::ClientState::test_new();
    client.shell = Some(merged());
    client.reported_size = SIZE;
    assert!(!client.present_activity_step(), "nothing is on the screen");
    let shell = client.shell.as_mut().expect("shell");
    let frame = shell.compose(SIZE.0, SIZE.1).expect("frame");
    assert!(client.try_present_frame_to(&mut std::io::sink(), frame));

    let mut whole = merged();
    for turn in 1..=3 {
        client.shell.as_mut().expect("shell").config.spinner_frame = turn;
        assert!(client.present_activity_step());
        whole.config.spinner_frame = turn;
        let whole = whole.compose(SIZE.0, SIZE.1).expect("frame").frame;
        assert!(client.blit_encoder.shown() == Some(&whole));
    }
    client.shell.as_mut().expect("shell").config.spinner_frame = 4;
    client.request_repaint();
    assert!(!client.present_activity_step(), "all of it is due");
}

/// Run with `cargo test --release activity_step_cost -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn activity_step_cost() {
    let mut state = merged();
    for whole in [true, false] {
        let mut encoder = crate::protocol::render_ansi::BlitEncoder::new();
        let frame = state.compose(SIZE.0, SIZE.1).expect("frame").frame;
        let encoded = encoder.encode(&frame, true);
        encoder.commit(frame, encoded);
        let mut spent = Vec::new();
        for _ in 0..200 {
            // A window at rest: the caches are cold again at each step.
            std::thread::sleep(std::time::Duration::from_millis(20));
            state.config.spinner_frame = state.config.spinner_frame.wrapping_add(1);
            let start = std::time::Instant::now();
            if whole {
                let frame = state.compose(SIZE.0, SIZE.1).expect("frame").frame;
                let encoded = encoder.encode(&frame, false);
                encoder.commit(frame, encoded);
            } else {
                let shown = encoder.shown().expect("frame");
                let step = state.activity_step(shown).expect("a step");
                let encoded = encoder.encode_patch(&step.rows, step.cursor.clone(), false);
                encoder.commit_patch(&step.rows, step.cursor, encoded.expect("it fits"));
            }
            spent.push(start.elapsed());
        }
        spent.sort_unstable();
        println!(
            "STEP whole frame {whole}: median {:?}, p90 {:?}",
            spent[100], spent[180]
        );
    }
}
