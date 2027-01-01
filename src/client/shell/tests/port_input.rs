use super::*;
use crossterm::event::{KeyCode, KeyModifiers};

fn press(state: &mut ClientShellState, code: KeyCode, modifiers: KeyModifiers) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        code, modifiers,
    ))])
}

#[test]
fn ac_prefix_list_parses_and_both_prefixes_own_the_command() {
    let config: Config = toml::from_str("[keys]\nprefix = [\"ctrl+s\", \"ctrl+;\"]\n").unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));

    for ch in ['s', ';'] {
        let outcome = press(&mut state, KeyCode::Char(ch), KeyModifiers::CONTROL);
        assert_eq!(state.mode, ClientShellMode::Prefix);
        assert!(outcome.requests.is_empty());
        assert!(outcome.actions.is_empty());
        let outcome = press(&mut state, KeyCode::Char('?'), KeyModifiers::empty());
        assert!(matches!(state.overlay, Some(ClientShellOverlay::Help(_))));
        assert!(outcome.requests.is_empty());
        state.overlay = None;
    }
}

#[test]
fn letter_range_indexed_bindings_dispatch_past_nine_and_compress_in_help() {
    let config: Config =
        toml::from_str("[keys]\nswitch_workspace = [\"alt+1..9\", \"alt+a..z\"]\n").unwrap();
    let mut projected = snapshot();
    projected.workspaces = (1..=12)
        .map(|number| {
            let mut workspace = projected.workspaces[0].clone();
            workspace.workspace_id = format!("ws_{number}");
            workspace.number = number;
            workspace.focused = number == 1;
            workspace
        })
        .collect();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(projected));

    let outcome = press(&mut state, KeyCode::Char('a'), KeyModifiers::ALT);
    assert!(
        outcome.requests.is_empty(),
        "the shortcut is never pane input"
    );
    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::Endpoint { request, .. }]
            if matches!(&request.method,
                crate::api::schema::Method::WorkspaceFocus(target)
                if target.workspace_id == "ws_10")
    ));
    let groups = crate::input::keybind_help_groups(
        &state.config.keybinds.keybinds,
        &state.config.keybinds.prefix,
    );
    let binding = groups
        .iter()
        .flat_map(|(_, entries)| entries)
        .find(|(_, label)| label.as_ref() == "switch workspace 1-9")
        .unwrap();
    assert_eq!(binding.0, "alt+1..9 / alt+a..z");
}

fn copy_entry_state(config: &Config, offset: u64, max_offset: u64) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
    state.set_snapshot(Box::new(snapshot()));
    let mut projected = surface();
    projected.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: offset,
        max_offset_from_bottom: max_offset,
        viewport_rows: 2,
    });
    state.set_pane_surface(projected);
    state.compose(106, 20).unwrap();
    state
}

fn entry_prefix(state: &mut ClientShellState) {
    press(state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert_eq!(state.mode, ClientShellMode::Prefix);
}

#[test]
fn prefix_page_up_enters_copy_mode_scrolled_and_repeats() {
    for (config, key) in [
        (Config::default(), KeyCode::PageUp),
        (
            toml::from_str("[keys]\ncopy_mode_page_up = \"prefix+f12\"\n").unwrap(),
            KeyCode::F(12),
        ),
    ] {
        let mut state = copy_entry_state(&config, 0, 20);
        entry_prefix(&mut state);
        let outcome = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(key, KeyModifiers::empty()).with_repeat_count(4),
        )]);
        assert_eq!(state.mode, ClientShellMode::Copy);
        assert_eq!(state.copy_mode.as_ref().unwrap().offset_from_bottom, 4);
        assert!(outcome.requests.is_empty());
        let outcome = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(key, KeyModifiers::empty())
                .with_kind(crossterm::event::KeyEventKind::Repeat)
                .with_repeat_count(2),
        )]);
        assert_eq!(state.copy_mode.as_ref().unwrap().offset_from_bottom, 6);
        assert!(outcome.requests.is_empty());
    }
}

#[test]
fn prefix_ctrl_u_and_a_bound_line_up_enter_copy_mode_scrolled() {
    let line_up: Config =
        toml::from_str("[keys]\ncopy_mode_line_up = \"prefix+ctrl+k\"\nsidebar_search = \"\"\n")
            .unwrap();
    for (config, ch) in [(Config::default(), 'u'), (line_up, 'k')] {
        let mut state = copy_entry_state(&config, 0, 20);
        entry_prefix(&mut state);
        press(&mut state, KeyCode::Char(ch), KeyModifiers::CONTROL);
        assert_eq!(state.mode, ClientShellMode::Copy);
        assert_eq!(state.copy_mode.as_ref().unwrap().offset_from_bottom, 1);
        assert_eq!(
            state.copy_mode.as_ref().unwrap().entry_offset_from_bottom,
            0
        );
    }
}

#[test]
fn prefix_ctrl_d_scrolls_an_open_copy_mode_back_down_without_losing_anchor() {
    let mut state = copy_entry_state(&Config::default(), 0, 20);
    entry_prefix(&mut state);
    press(&mut state, KeyCode::PageUp, KeyModifiers::empty());
    press(&mut state, KeyCode::Char('v'), KeyModifiers::empty());
    let anchor = state.copy_mode.as_ref().unwrap().selection;
    entry_prefix(&mut state);
    press(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(state.mode, ClientShellMode::Copy);
    let copy = state.copy_mode.as_ref().unwrap();
    assert_eq!(copy.offset_from_bottom, 0);
    assert_eq!(copy.selection, anchor);
    assert_eq!(copy.entry_offset_from_bottom, 0);
}

#[test]
fn downward_gestures_do_not_open_copy_mode_on_an_unscrolled_pane() {
    for (key, modifiers) in [
        (KeyCode::PageDown, KeyModifiers::empty()),
        (KeyCode::Char('d'), KeyModifiers::CONTROL),
        (KeyCode::Char('j'), KeyModifiers::CONTROL),
    ] {
        let mut state = copy_entry_state(&Config::default(), 0, 20);
        entry_prefix(&mut state);
        let outcome = press(&mut state, key, modifiers);
        assert_eq!(state.mode, ClientShellMode::Terminal);
        assert!(state.copy_mode.is_none());
        assert!(outcome.requests.is_empty());
        assert!(outcome.actions.is_empty());
    }
}

#[test]
fn prefix_page_up_without_scrollback_still_enters_copy_mode() {
    let mut state = copy_entry_state(&Config::default(), 0, 0);
    entry_prefix(&mut state);
    press(&mut state, KeyCode::PageUp, KeyModifiers::empty());
    assert_eq!(state.mode, ClientShellMode::Copy);
    assert_eq!(state.copy_mode.as_ref().unwrap().offset_from_bottom, 0);
}

#[test]
fn scroll_entry_repeats_do_not_cross_a_prefix_transition_or_pane_change() {
    let mut state = copy_entry_state(&Config::default(), 0, 20);
    entry_prefix(&mut state);
    press(&mut state, KeyCode::PageUp, KeyModifiers::empty());
    entry_prefix(&mut state);
    let repeat = || {
        crate::input::TerminalKey::new(KeyCode::PageUp, KeyModifiers::empty())
            .with_kind(crossterm::event::KeyEventKind::Repeat)
    };
    state.handle_raw_events(vec![RawInputEvent::Key(repeat())]);
    assert_eq!(state.mode, ClientShellMode::Prefix);
    assert_eq!(state.copy_mode.as_ref().unwrap().offset_from_bottom, 1);
    press(&mut state, KeyCode::Esc, KeyModifiers::empty());
    state.handle_raw_events(vec![RawInputEvent::Key(repeat())]);
    assert_eq!(
        state.copy_mode.as_ref().unwrap().offset_from_bottom,
        1,
        "returning to Copy does not resurrect a suppressed lease"
    );
}

#[test]
fn the_downward_scroll_gestures_are_discoverable_in_the_help_panel() {
    let config = Config::default();
    let keybinds = config.keybinds();
    let groups = crate::input::keybind_help_groups(&keybinds, &config.prefix_keys());
    for (label, binding) in [
        ("scroll page down", "prefix+pagedown"),
        ("scroll half page down", "prefix+ctrl+d"),
        ("scroll line down", "prefix+ctrl+j"),
    ] {
        let entry = groups
            .iter()
            .flat_map(|(_, entries)| entries)
            .find(|(_, actual)| actual.as_ref() == label)
            .unwrap();
        assert_eq!(entry.0, binding);
    }
}

fn repeat_state(ms: u64) -> ClientShellState {
    let config: Config = toml::from_str(&format!("[ui]\nrepeat_time_ms = {ms}\n")).unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state
}

fn is_focus_move(outcome: &ClientShellInput) -> bool {
    outcome.requests.is_empty() && !outcome.actions.is_empty()
}

fn prefix_then(state: &mut ClientShellState, ch: char) -> ClientShellInput {
    press(state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    press(state, KeyCode::Char(ch), KeyModifiers::empty())
}

/// What is typed before that waits for it (fork issue 682).
fn move_is_over(state: &mut ClientShellState) {
    let asked = state.pending_requests.keys().next().unwrap().clone();
    state.cancel_endpoint_request(&asked);
    state.settle_switch(MachineChange::Over, std::time::Instant::now());
}

#[test]
fn repeat_window_is_off_by_default_so_a_second_move_key_reaches_the_pane() {
    let mut state = repeat_state(0);
    assert!(is_focus_move(&prefix_then(&mut state, 'l')));
    assert!(!state.repeat_window_open());
    move_is_over(&mut state);
    let outcome = press(&mut state, KeyCode::Char('l'), KeyModifiers::empty());
    assert!(outcome.actions.is_empty());
    assert!(!outcome.requests.is_empty(), "the key is pane input");
}

#[test]
fn repeat_window_keeps_moving_within_the_window_and_restarts_it() {
    let mut state = repeat_state(60_000);
    assert!(is_focus_move(&prefix_then(&mut state, 'l')));
    assert!(state.repeat_window_open());
    for ch in ['l', 'h', 'j'] {
        move_is_over(&mut state);
        let outcome = press(&mut state, KeyCode::Char(ch), KeyModifiers::empty());
        assert!(is_focus_move(&outcome), "{ch} repeats the move");
        assert!(state.repeat_window_open());
    }
}

#[test]
fn repeat_window_ends_after_the_deadline_and_the_key_goes_to_the_pane() {
    let mut state = repeat_state(60_000);
    prefix_then(&mut state, 'l');
    move_is_over(&mut state);
    state.repeat_until = Some(std::time::Instant::now() - std::time::Duration::from_millis(1));
    let outcome = press(&mut state, KeyCode::Char('l'), KeyModifiers::empty());
    assert!(outcome.actions.is_empty());
    assert!(!outcome.requests.is_empty());
    assert!(!state.repeat_window_open());
}

#[test]
fn repeat_window_tick_closes_it_and_asks_for_a_repaint() {
    let mut state = repeat_state(60_000);
    prefix_then(&mut state, 'l');
    let now = std::time::Instant::now();
    assert!(!state.tick_repeat_window(now));
    assert!(state.tick_repeat_window(now + std::time::Duration::from_secs(61)));
    assert!(!state.repeat_window_open());
}

#[test]
fn repeat_window_ends_on_a_non_move_key_which_is_delivered_normally() {
    let mut state = repeat_state(60_000);
    prefix_then(&mut state, 'l');
    move_is_over(&mut state);
    let outcome = press(&mut state, KeyCode::Char('x'), KeyModifiers::empty());
    assert!(outcome.actions.is_empty());
    assert!(!outcome.requests.is_empty(), "x is pane input");
    assert!(!state.repeat_window_open());
    let outcome = press(&mut state, KeyCode::Char('l'), KeyModifiers::empty());
    assert!(outcome.actions.is_empty(), "the window is gone");
    assert!(!outcome.requests.is_empty());
}

#[test]
fn a_prefix_action_that_is_not_a_pane_move_opens_no_window() {
    let mut state = repeat_state(60_000);
    prefix_then(&mut state, 'z');
    assert!(!state.repeat_window_open());
}
