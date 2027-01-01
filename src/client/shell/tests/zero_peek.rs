//! A look at the space numbered 0 that goes back by itself (fork issue 588).

use std::time::{Duration, Instant};

use super::*;
use crate::client::shell::zero_peek::{PeekWhile, ZeroPeek};
use crate::config::TabBarStyleConfig;
use crossterm::event::{KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};

/// On the memory figures, at the right end of a bar 160 cells wide.
const STATUS: (u16, u16) = (154, 0);
const DOWN: MouseEventKind = MouseEventKind::Down(MouseButton::Left);
const UP: MouseEventKind = MouseEventKind::Up(MouseButton::Left);
const DRAG: MouseEventKind = MouseEventKind::Drag(MouseButton::Left);

/// Spaces `ws_1`, `mon` and `third`; `ws_1` shows. `mon` is number 0 when `pinned`.
fn three_spaces(style: TabBarStyleConfig, pinned: bool) -> ClientShellState {
    let mut config = Config::default();
    config.ui.sidebar.spaces.zero = Some("mon".into());
    config.ui.tab_bar_style = style;
    let mut config = ClientShellConfig::from_config(&config);
    config.mobile_width_threshold = 0;
    let mut projected = snapshot();
    for name in ["mon", "third"] {
        let mut space = projected.workspaces[0].clone();
        space.workspace_id = name.into();
        space.label = name.into();
        space.focused = false;
        projected.workspaces.push(space);
    }
    projected.tab_bar_right = vec![crate::protocol::ClientShellTabStatusSegment {
        text: "9.6G / 64G".into(),
        accent: false,
    }];
    if pinned {
        projected
            .resource_facts
            .get_or_insert_with(Default::default)
            .workspace_pins = Some([("mon".to_owned(), 1)].into());
    }
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state.compose(160, 24).expect("frame");
    assert!(super::contains(state.hits.status_entries, STATUS));
    state
}

/// The server's answer to a focus.
fn shows(state: &mut ClientShellState, id: &str) {
    let mut projected = state.snapshot.as_deref().unwrap().clone();
    projected.revision += 1;
    projected.focused_workspace_id = Some(id.into());
    for space in &mut projected.workspaces {
        space.focused = space.workspace_id == id;
    }
    let drawn = state.hits.status_entries;
    state.set_snapshot(Box::new(projected));
    // The next frame has them in the same place.
    state.hits.status_entries = drawn;
}

fn mouse(state: &mut ClientShellState, kind: MouseEventKind) -> Vec<String> {
    went(
        &state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind,
            column: STATUS.0,
            row: STATUS.1,
            modifiers: KeyModifiers::empty(),
        })]),
    )
}

fn double_click(state: &mut ClientShellState) -> Vec<String> {
    state.last_status_click = None;
    [DOWN, UP, DOWN, UP]
        .into_iter()
        .flat_map(|kind| mouse(state, kind))
        .collect()
}

fn alt_o(state: &mut ClientShellState, kind: KeyEventKind) -> Vec<String> {
    let key = crate::input::TerminalKey::new(KeyCode::Char('o'), KeyModifiers::ALT);
    went(&state.handle_raw_events(vec![RawInputEvent::Key(key.with_kind(kind))]))
}

fn tick(state: &mut ClientShellState, after_ms: u64) -> Vec<String> {
    let mut outcome = ClientShellInput::default();
    state.tick_zero_peek(
        Instant::now() + Duration::from_millis(after_ms),
        &mut outcome,
    );
    went(&outcome)
}

/// The spaces the client asked for.
fn went(outcome: &ClientShellInput) -> Vec<String> {
    outcome
        .actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => match &request.method {
                crate::api::schema::Method::WorkspaceFocus(target) => {
                    Some(target.workspace_id.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

const NOWHERE: [&str; 0] = [];

#[test]
fn holding_the_status_entries_shows_the_zero_space_until_the_release() {
    for style in [TabBarStyleConfig::Coins, TabBarStyleConfig::Classic] {
        let mut state = three_spaces(style, true);
        assert_eq!(mouse(&mut state, DOWN), NOWHERE);
        assert_eq!(tick(&mut state, 100), NOWHERE, "a click shows nothing");
        assert_eq!(tick(&mut state, 250), ["mon"]);
        // The release can come before the server's answer.
        let mut early = three_spaces(style, true);
        mouse(&mut early, DOWN);
        tick(&mut early, 250);
        assert_eq!(mouse(&mut early, UP), ["ws_1"]);

        shows(&mut state, "mon");
        assert_eq!(mouse(&mut state, DRAG), NOWHERE);
        assert_eq!(tick(&mut state, 60_000), NOWHERE, "as long as it is held");
        assert_eq!(mouse(&mut state, UP), ["ws_1"]);
        shows(&mut state, "ws_1");
        assert_eq!(mouse(&mut state, UP), NOWHERE);
        assert!(state.zero_peek.is_none());
    }
}

#[test]
fn a_double_click_on_the_status_entries_goes_to_the_zero_space_and_another_one_back() {
    let mut state = three_spaces(TabBarStyleConfig::Coins, true);
    assert_eq!(mouse(&mut state, DOWN), NOWHERE);
    assert_eq!(mouse(&mut state, UP), NOWHERE);
    assert_eq!(mouse(&mut state, DOWN), ["mon"]);
    shows(&mut state, "mon");
    assert_eq!(tick(&mut state, 60_000), NOWHERE);
    assert_eq!(mouse(&mut state, UP), NOWHERE);

    assert_eq!(double_click(&mut state), ["ws_1"]);
    shows(&mut state, "ws_1");
    // Also when a key or the list led to the zero space.
    shows(&mut state, "third");
    shows(&mut state, "mon");
    assert_eq!(double_click(&mut state), ["third"]);
    // The space from before was closed.
    let mut projected = state.snapshot.as_deref().unwrap().clone();
    projected.revision += 1;
    projected
        .workspaces
        .retain(|space| space.workspace_id != "third");
    let drawn = state.hits.status_entries;
    state.set_snapshot(Box::new(projected));
    state.hits.status_entries = drawn;
    assert_eq!(double_click(&mut state), NOWHERE);
}

#[test]
fn a_peek_does_not_pull_back_from_a_third_space_or_start_in_the_zero_space() {
    let mut state = three_spaces(TabBarStyleConfig::Coins, true);
    mouse(&mut state, DOWN);
    tick(&mut state, 250);
    shows(&mut state, "third");
    assert_eq!(mouse(&mut state, UP), NOWHERE);

    shows(&mut state, "mon");
    mouse(&mut state, DOWN);
    assert_eq!(tick(&mut state, 250), NOWHERE);
    assert_eq!(mouse(&mut state, UP), NOWHERE);
}

#[test]
fn a_lost_release_ends_with_the_next_move_of_the_mouse() {
    let mut state = three_spaces(TabBarStyleConfig::Coins, true);
    mouse(&mut state, DOWN);
    tick(&mut state, 250);
    shows(&mut state, "mon");
    assert_eq!(mouse(&mut state, MouseEventKind::Moved), ["ws_1"]);
}

#[test]
fn the_peek_key_shows_the_zero_space_while_it_is_held() {
    let mut state = three_spaces(TabBarStyleConfig::Coins, true);
    state.set_host_reports_key_releases(true);
    assert_eq!(alt_o(&mut state, KeyEventKind::Press), ["mon"]);
    shows(&mut state, "mon");
    assert_eq!(alt_o(&mut state, KeyEventKind::Repeat), NOWHERE);
    assert_eq!(mouse(&mut state, MouseEventKind::Moved), NOWHERE);
    assert_eq!(tick(&mut state, 60_000), NOWHERE);
    let Some(ZeroPeek::Showing {
        lasts: PeekWhile::KeyDown { since, .. },
        ..
    }) = state.zero_peek.as_mut()
    else {
        panic!("the key is down");
    };
    *since -= Duration::from_secs(1);
    assert_eq!(alt_o(&mut state, KeyEventKind::Release), ["ws_1"]);
}

#[test]
fn a_tap_of_the_peek_key_shows_it_for_a_while_or_until_the_next_key() {
    for releases in [true, false] {
        let mut state = three_spaces(TabBarStyleConfig::Coins, true);
        state.set_host_reports_key_releases(releases);
        let tap = |state: &mut ClientShellState| {
            assert_eq!(alt_o(state, KeyEventKind::Press), ["mon"]);
            if releases {
                assert_eq!(alt_o(state, KeyEventKind::Release), NOWHERE);
            }
            shows(state, "mon");
        };
        tap(&mut state);
        assert_eq!(tick(&mut state, 2_000), NOWHERE);
        // Its own key again makes it last, as a held key does without releases.
        assert_eq!(alt_o(&mut state, KeyEventKind::Press), NOWHERE);
        assert_eq!(tick(&mut state, 3_100), ["ws_1"]);
        shows(&mut state, "ws_1");

        tap(&mut state);
        let outcome = state.handle_input_bytes(b"x");
        assert_eq!(went(&outcome), ["ws_1"]);
        assert!(outcome.requests.is_empty(), "the key goes no further");
        shows(&mut state, "ws_1");

        // A click stays where it is.
        tap(&mut state);
        assert_eq!(mouse(&mut state, DOWN), NOWHERE);
        assert_eq!(mouse(&mut state, UP), NOWHERE);
        assert_eq!(tick(&mut state, 60_000), NOWHERE);
    }
}

#[test]
fn without_a_zero_space_nothing_shows_and_the_key_is_the_panes() {
    let mut state = three_spaces(TabBarStyleConfig::Coins, false);
    mouse(&mut state, DOWN);
    assert_eq!(tick(&mut state, 250), NOWHERE);
    mouse(&mut state, UP);
    assert_eq!(mouse(&mut state, DOWN), NOWHERE);
    let key = crate::input::TerminalKey::new(KeyCode::Char('o'), KeyModifiers::ALT);
    let outcome = state.handle_raw_events(vec![RawInputEvent::Key(key)]);
    assert!(state.zero_peek.is_none());
    assert!(!outcome.requests.is_empty(), "the pane gets the key");
}

/// Fork issue 682: what is typed while the button is down, once for the way there and once
/// for the way back.
#[test]
fn text_during_the_hold_goes_to_the_space_that_was_asked_for() {
    fn types(state: &mut ClientShellState, text: &str) -> Vec<String> {
        panes(&state.handle_input_bytes(text.as_bytes()))
    }
    fn panes(outcome: &ClientShellInput) -> Vec<String> {
        let requests = outcome.requests.iter();
        requests
            .filter_map(|request| match request {
                ClientMessage::ClientShellPaneInput { pane_id, .. } => Some(pane_id.clone()),
                _ => None,
            })
            .collect()
    }
    fn arrives(state: &mut ClientShellState, space: &str, pane: &str) -> Vec<String> {
        let asked = state.pending_requests.keys().next().unwrap().clone();
        let yes = Ok(crate::api::schema::ResponseResult::Ok {});
        state.handle_endpoint_result("boot-1", &asked, yes);
        state.snapshot.as_mut().unwrap().focused_pane_id = Some(pane.into());
        shows(state, space);
        let mut picture = surface();
        picture.projection_revision = state.snapshot.as_deref().unwrap().revision;
        picture.surface_revision = state.pane_surface.as_ref().unwrap().surface_revision + 1;
        picture.panes[0].pane_id = pane.into();
        state.set_pane_surface(picture);
        let outcomes = state.settle_switch(MachineChange::Over, Instant::now());
        outcomes.iter().flat_map(panes).collect()
    }
    let mut state = three_spaces(TabBarStyleConfig::Coins, true);
    let before = state.snapshot.as_deref().unwrap().focused_pane_id.clone();
    let before = before.unwrap();
    mouse(&mut state, DOWN);
    assert_eq!(tick(&mut state, 250), ["mon"]);
    assert_eq!(types(&mut state, "x"), NOWHERE);
    assert_eq!(arrives(&mut state, "mon", "zero"), ["zero"]);

    assert_eq!(mouse(&mut state, UP), ["ws_1"]);
    assert_eq!(types(&mut state, "y"), NOWHERE);
    assert_eq!(
        arrives(&mut state, "ws_1", &before),
        std::slice::from_ref(&before)
    );
    assert!(state.visible_endpoint_notice.is_none());

    // The release comes before the space does: the text for it is dropped, and says so.
    mouse(&mut state, DOWN);
    assert_eq!(tick(&mut state, 250), ["mon"]);
    assert_eq!(types(&mut state, "x"), NOWHERE);
    assert_eq!(mouse(&mut state, UP), ["ws_1"]);
    let notice = state.visible_endpoint_notice.as_ref().expect("a notice");
    assert_eq!(notice.title, "Keys not sent");
}
