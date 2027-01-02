//! The note over the open pane while its machine is away (fork issue 630).

use std::time::{Duration, Instant};

use super::ghosts::{config, dim, lab, text, Window, COLS, LAB, MERGED, PER_HOST, PRIORITY, ROWS};
use super::*;
use crate::client::shell::ghosts::{HOLD, SINK};
use crate::client::shell::NextTry;
use crate::config::GhostsConfig;

fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

/// A window with a pane of `Lab` on screen.
fn on_lab(config: &Config) -> Window {
    let mut window = Window::new(config);
    assert!(window.state.activate_endpoint_projection(&window.lab));
    show_picture(&mut window);
    window.draw();
    window
}

/// The server sends the picture of the open pane.
fn show_picture(window: &mut Window) {
    let mut surface = surface();
    surface.boot_id = "boot-2".into();
    window.state.set_pane_surface(surface);
}

/// Lets time pass as the client loop does, the next attempt being at `next`.
fn wait(window: &mut Window, time: Duration, next: Option<NextTry>) -> bool {
    window.wait(time) | window.state.tick_pane_note(window.now, |_| next)
}

/// The box as it is drawn, if it is.
fn note(window: &mut Window) -> Option<String> {
    let frame = window.draw();
    let rect = window.state.hits.pane_note;
    (!rect.is_empty()).then(|| text(&frame, rect))
}

fn press(window: &mut Window, code: KeyCode, modifiers: KeyModifiers) -> ClientShellInput {
    let key = crate::input::TerminalKey::new(code, modifiers);
    let events = vec![crate::raw_input::RawInputEvent::Key(key)];
    window.state.handle_raw_events(events)
}

fn to_the_pane(input: &ClientShellInput) -> bool {
    let mut requests = input.requests.iter();
    requests.any(|request| matches!(request, ClientMessage::ClientShellPaneInput { .. }))
}

#[test]
fn the_note_comes_after_ten_seconds_and_counts() {
    let mut window = on_lab(&config(MERGED, PRIORITY));
    let live = window.draw();
    window.lose();
    let next = window.now + secs(24);
    wait(&mut window, secs(0), Some(NextTry::At(next)));
    let held = window.draw();
    assert!(held.cells == live.cells, "at the loss");
    // Only the cursor goes at once, as without the setting: keys go nowhere.
    assert!(held.cursor.is_none() && live.cursor.is_some());
    wait(
        &mut window,
        HOLD - Duration::from_millis(1),
        Some(NextTry::At(next)),
    );
    assert!(window.draw() == held, "9.9 s");

    let millisecond = Duration::from_millis(1);
    assert!(wait(&mut window, millisecond, Some(NextTry::At(next))));
    assert_eq!(
        note(&mut window).as_deref(),
        Some(
            "┌──────────────────────────────────────┐\n\
             │ Lab is away                  for 10s │\n\
             │                                      │\n\
             │ next try in 14s                      │\n\
             │ what you type goes nowhere           │\n\
             │                                      │\n\
             │ enter try now                        │\n\
             └──────────────────────────────────────┘"
        )
    );
    // The picture and the tabs are dim, and there is nothing to type into.
    let frame = window.draw();
    let layout = window.state.layout(COLS, ROWS);
    let picture = layout.pane_surface;
    assert_eq!(
        text(&frame, Rect::new(picture.x, picture.y, 4, 2)),
        "LIVE\nPANE"
    );
    assert!(dim(&frame, Rect::new(picture.x, picture.y, 4, 2)));
    assert!(dim(&frame, layout.tab_bar));
    assert!(frame.cursor.is_none());

    // It is drawn again only when it says something else.
    let quarter = Duration::from_millis(250);
    assert!(!wait(&mut window, quarter, Some(NextTry::At(next))));
    assert!(wait(&mut window, secs(1), Some(NextTry::At(next))));
    wait(&mut window, SINK, Some(NextTry::Now));
    let text = note(&mut window).expect("note");
    assert!(text.contains("for 1m"), "{text}");
    assert!(text.contains("trying now"), "{text}");
    assert!(!text.contains("enter"), "{text}");
    wait(&mut window, SINK, Some(NextTry::OnInput));
    let text = note(&mut window).expect("note");
    assert!(text.contains("next try with your next key"), "{text}");
    assert_eq!(window.state.active_endpoint_id, window.lab);
}

#[test]
fn the_note_goes_with_a_new_picture_and_not_before() {
    let mut window = on_lab(&config(PER_HOST, PRIORITY));
    window.lose();
    wait(&mut window, HOLD, Some(NextTry::Now));
    // The link is back, but the picture is still the old one.
    window.back(lab("boot-2", &LAB));
    wait(&mut window, secs(0), None);
    let text = note(&mut window).expect("note");
    assert!(text.contains("Lab is back"), "{text}");
    assert!(text.contains("waiting for its screen"), "{text}");
    let input = press(&mut window, KeyCode::Char('l'), KeyModifiers::NONE);
    assert!(!to_the_pane(&input));
    // It drops again: still the same old picture.
    window.lose();
    wait(&mut window, secs(1), Some(NextTry::Now));
    assert!(note(&mut window).is_some_and(|text| text.contains("Lab is away")));

    window.back(lab("boot-2", &LAB));
    show_picture(&mut window);
    assert_eq!(note(&mut window), None, "at once");
    wait(&mut window, secs(0), None);
    assert_eq!(note(&mut window), None);
    let frame = window.draw();
    assert!(frame.cursor.is_some());
    let input = press(&mut window, KeyCode::Char('l'), KeyModifiers::NONE);
    assert!(to_the_pane(&input));

    // Another machine on screen has no note.
    window.lose();
    wait(&mut window, HOLD, Some(NextTry::Now));
    let local = ClientEndpointId::Local;
    assert!(window.state.activate_endpoint_projection(&local));
    window.state.set_pane_surface(surface());
    assert_eq!(note(&mut window), None);
    wait(&mut window, secs(1), Some(NextTry::Now));
    assert_eq!(note(&mut window), None);
}

#[test]
fn keys_go_nowhere_and_enter_tries_now() {
    let mut window = on_lab(&config(PER_HOST, PRIORITY));
    let far = Some(NextTry::At(window.now + secs(3600)));
    window.lose();
    // In the first seconds as without the setting: the client loop drops what it gets.
    assert!(to_the_pane(&press(
        &mut window,
        KeyCode::Enter,
        KeyModifiers::NONE
    )));
    assert!(window.state.take_machine_retries().is_empty());
    wait(&mut window, HOLD, far);
    note(&mut window);

    for code in [KeyCode::Char('l'), KeyCode::Up, KeyCode::Esc] {
        let input = press(&mut window, code, KeyModifiers::NONE);
        assert!(!to_the_pane(&input));
    }
    let input = press(&mut window, KeyCode::Enter, KeyModifiers::SHIFT);
    assert!(!to_the_pane(&input));
    assert!(window.state.take_machine_retries().is_empty());
    let input = press(&mut window, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!to_the_pane(&input) && input.repaint);
    assert_eq!(
        window.state.take_machine_retries(),
        vec![window.lab.clone()]
    );
    assert!(window.state.pane_note_shown(), "until it is back");

    // A click on the box does the same, one beside it does not.
    let rect = window.state.hits.pane_note;
    let mut click = |x: u16, y: u16| {
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            let mouse = crossterm::event::MouseEvent {
                kind,
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            };
            let event = crate::raw_input::RawInputEvent::Mouse(mouse);
            window.state.handle_raw_events(vec![event]);
        }
        window.state.take_machine_retries().len()
    };
    assert_eq!(click(rect.x - 1, rect.y), 0);
    assert_eq!(click(rect.x + 3, rect.y + 3), 1);

    // The rest of the window works: the prefix, a panel over the note, the sidebar.
    press(&mut window, KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert_eq!(window.state.mode, ClientShellMode::Prefix);
    press(&mut window, KeyCode::Char('?'), KeyModifiers::NONE);
    assert!(window.state.overlay.is_some());
    press(&mut window, KeyCode::Enter, KeyModifiers::NONE);
    assert!(window.state.take_machine_retries().is_empty());
    window.state.overlay = None;
    window.state.mode = ClientShellMode::Terminal;
    let painter = {
        window.draw();
        window.agent("painter")
    };
    let mouse = crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: painter.x + 4,
        row: painter.y,
        modifiers: KeyModifiers::NONE,
    };
    let event = crate::raw_input::RawInputEvent::Mouse(mouse);
    let input = window.state.handle_raw_events(vec![event]);
    assert!(input
        .actions
        .iter()
        .any(|action| matches!(action, ClientShellAction::ActivateEndpoint { .. })));
}

#[test]
fn the_note_says_when_the_machine_needs_a_person() {
    let mut window = on_lab(&config(PER_HOST, PRIORITY));
    window.lose();
    let id = window.lab.clone();
    for (message, says) in [
        ("Permission denied (publickey).", "it asks for a login"),
        ("unsupported remote platform", "it answers with an error"),
    ] {
        window.status(ClientEndpointStatus::Attention);
        window.state.set_machine_diagnostic(&id, message.into());
        wait(&mut window, HOLD, Some(NextTry::Now));
        let text = note(&mut window).expect("note");
        assert!(text.contains(says), "{text}");
    }
}

/// Fork issue 667. Most updates of a machine end in a second or two.
#[test]
fn a_note_that_typing_brought_does_not_flash_and_holds_no_key_back() {
    let millis = Duration::from_millis;
    let mut window = on_lab(&config(PER_HOST, PRIORITY));
    let live = window.draw();
    window.lose();
    window.wait(secs(2));
    window.state.typed_into_a_loss(&window.lab);
    assert!(wait(&mut window, secs(0), Some(NextTry::Now)));
    let text = note(&mut window).expect("note");
    for said in ["Lab is away", "for 2s", "trying now", "goes nowhere"] {
        assert!(text.contains(said), "{said}: {text}");
    }

    wait(&mut window, millis(300), Some(NextTry::Now));
    window.back(lab("boot-2", &LAB));
    show_picture(&mut window);
    let box_of_it = "┌──────────────────────────────────────┐\n\
                     │ Lab is back                          │\n\
                     │                                      │\n\
                     │ you can type again                   │\n\
                     │                                      │\n\
                     │                                      │\n\
                     │                                      │\n\
                     └──────────────────────────────────────┘";
    for time in [0, 300, 399] {
        wait(&mut window, millis(time), None);
        assert_eq!(note(&mut window).as_deref(), Some(box_of_it), "{time}");
        let input = press(&mut window, KeyCode::Char('l'), KeyModifiers::NONE);
        assert!(to_the_pane(&input), "{time}");
        let input = press(&mut window, KeyCode::Enter, KeyModifiers::NONE);
        assert!(to_the_pane(&input), "{time}");
    }
    // The picture is the new one, and a click on the box asks for nothing.
    let frame = window.draw();
    let picture = window.state.layout(COLS, ROWS).pane_surface;
    assert!(!dim(&frame, Rect::new(picture.x, picture.y, 4, 2)));
    assert!(frame.cursor.is_some());
    let rect = window.state.hits.pane_note;
    let mouse = crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + 3,
        row: rect.y + 3,
        modifiers: KeyModifiers::NONE,
    };
    let input = window
        .state
        .handle_raw_events(vec![crate::raw_input::RawInputEvent::Mouse(mouse)]);
    assert!(!to_the_pane(&input));
    assert!(window.state.take_machine_retries().is_empty());

    // A cursor under the box does not shine through it.
    let (x, y) = (rect.x + 3 - picture.x, rect.y + 3 - picture.y);
    let mut below = surface();
    below.boot_id = "boot-2".into();
    let whole = Buffer::empty(Rect::new(0, 0, picture.width, picture.height));
    let cursor = below.frame.cursor.take();
    let cursor = cursor.map(|cursor| crate::protocol::CursorState { x, y, ..cursor });
    below.frame = FrameData::from_ratatui_buffer_with_hyperlinks(&whole, cursor, &[]);
    let pane = &mut below.panes[0];
    for rect in [&mut pane.rect, &mut pane.inner_rect] {
        (rect.width, rect.height) = (picture.width, picture.height);
    }
    window.state.set_pane_surface(below);
    assert!(note(&mut window).is_some());
    assert!(window.draw().cursor.is_none());

    assert!(wait(&mut window, millis(1), None));
    assert_eq!(note(&mut window), None);
    assert!(window.draw().cursor.is_some());
    show_picture(&mut window);
    assert_eq!(note(&mut window), None);
    assert!(window.draw().cells == live.cells);
}

/// It is lost again while the box still says that it is back.
#[test]
fn a_second_loss_starts_from_the_beginning() {
    let mut window = on_lab(&config(PER_HOST, PRIORITY));
    window.lose();
    window.state.typed_into_a_loss(&window.lab);
    wait(&mut window, secs(0), Some(NextTry::Now));
    window.back(lab("boot-2", &LAB));
    show_picture(&mut window);
    wait(&mut window, Duration::from_millis(200), None);
    assert!(note(&mut window).is_some_and(|text| text.contains("Lab is back")));
    window.lose();
    wait(&mut window, secs(0), Some(NextTry::Now));
    assert_eq!(note(&mut window), None, "ten quiet seconds");
    window.state.typed_into_a_loss(&window.lab);
    wait(&mut window, secs(0), Some(NextTry::Now));
    assert!(note(&mut window).is_some_and(|text| text.contains("Lab is away")));
}

/// Output of the pane does not draw over the box.
#[test]
fn the_fast_path_waits_for_the_box_to_go() {
    let mut window = on_lab(&config(PER_HOST, PRIORITY));
    window.lose();
    window.state.typed_into_a_loss(&window.lab);
    wait(&mut window, secs(0), Some(NextTry::Now));
    assert!(window.state.pane_note_drawn());
    window.back(lab("boot-2", &LAB));
    show_picture(&mut window);
    for (time, drawn) in [(0, true), (2, false)] {
        wait(&mut window, secs(time), None);
        window.draw();
        assert_eq!(window.state.pane_note_drawn(), drawn);
        let current = window.state.pane_surface.as_ref().expect("picture");
        let patch = crate::protocol::PaneSurfacePatch {
            boot_id: current.boot_id.clone(),
            projection_revision: current.projection_revision,
            base_surface_revision: current.surface_revision,
            surface_revision: current.surface_revision + 1,
            panes: current.panes.clone(),
            rows: Vec::new(),
            cursor: current.frame.cursor.clone(),
        };
        let blocker = super::super::surface_patch::fast_path_blocker(&window.state, &patch);
        assert_eq!(blocker.is_some_and(|why| why.ends_with("pane_note")), drawn);
    }
}

#[test]
fn no_note_with_the_setting_off_or_in_a_narrow_window() {
    let mut off = config(PER_HOST, PRIORITY);
    off.ui.ghosts = GhostsConfig::Off;
    let mut window = on_lab(&off);
    window.lose();
    window.state.typed_into_a_loss(&window.lab);
    for time in [secs(0), HOLD, SINK] {
        wait(&mut window, time, Some(NextTry::Now));
        assert_eq!(note(&mut window), None);
        assert!(!window.state.loss_is_held(&window.lab));
        let rows = frame_rows(&window.draw());
        assert!(rows[0].contains("Lab · reconnecting"), "{}", rows[0]);
    }
    assert!(to_the_pane(&press(
        &mut window,
        KeyCode::Enter,
        KeyModifiers::NONE
    )));

    // Off by a reload while it shows.
    let mut window = on_lab(&config(PER_HOST, PRIORITY));
    window.lose();
    wait(&mut window, HOLD, Some(NextTry::Now));
    assert!(note(&mut window).is_some());
    window.state.config.apply_live_config(&off, &[], &[]);
    window.state.refresh_ghosts(window.now);
    wait(&mut window, secs(0), Some(NextTry::Now));
    assert_eq!(note(&mut window), None);

    let narrow = |ghosts| {
        let mut config = config(PER_HOST, PRIORITY);
        config.ui.ghosts = ghosts;
        let mut window = on_lab(&config);
        window.lose();
        window.state.typed_into_a_loss(&window.lab);
        [secs(0), HOLD, SINK].map(|time| {
            wait(&mut window, time, Some(NextTry::Now));
            window.state.compose(44, 60).expect("frame");
            assert!(!window.state.pane_note_shown());
            window.state.compose(44, 60).expect("frame").frame
        })
    };
    assert!(narrow(GhostsConfig::Away) == narrow(GhostsConfig::Off));
}

/// A pane too small for the box is only dim.
#[test]
fn a_small_pane_has_a_smaller_note_or_none() {
    let mut window = on_lab(&config(PER_HOST, PRIORITY));
    window.lose();
    wait(
        &mut window,
        HOLD,
        Some(NextTry::At(Instant::now() + secs(99))),
    );
    window.draw();
    for (width, height) in [
        (80, 30),
        (40, 8),
        (30, 6),
        (16, 4),
        (15, 4),
        (16, 3),
        (0, 0),
    ] {
        let area = Rect::new(2, 1, width, height);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 90, 40));
        let rect = window.state.paint_pane_note(&mut buffer, area);
        assert_eq!(rect.is_some(), width >= 16 && height >= 4);
        assert!(rect.is_none_or(|rect| rect.intersection(area) == rect));
    }
}
