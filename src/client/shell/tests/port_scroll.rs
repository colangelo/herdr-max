use super::*;
use crate::api::schema::{Method, PaneApplicationScrollIntent as Intent, ResponseResult};

fn state(effective: Option<&str>, display: Option<&str>) -> ClientShellState {
    let mut projected = snapshot();
    if effective.is_some() || display.is_some() {
        projected.agents.push(ClientShellAgent {
            pane_id: "pane_1".into(),
            workspace_id: "ws_1".into(),
            tab_id: "tab_1".into(),
            name: None,
            display_agent: display.map(str::to_owned),
            agent: effective.map(str::to_owned),
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            agent_status: AgentStatus::Idle,
            state_change_seq: 0,
            state_labels: Vec::new(),
            tokens: Vec::new(),
            focused: true,
        });
    }
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(projected));
    let mut pane_surface = surface();
    pane_surface.panes[0].alternate_screen_active = true;
    pane_surface.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 0,
        viewport_rows: 2,
    });
    state.set_pane_surface(pane_surface);
    state.compose(106, 20).unwrap();
    state
}

fn key(state: &mut ClientShellState, code: KeyCode, modifiers: KeyModifiers) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        code, modifiers,
    ))])
}

fn enter(state: &mut ClientShellState) -> ClientShellInput {
    key(state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    let outcome = key(state, KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(state.mode, ClientShellMode::Scroll);
    outcome
}

fn scroll_request(actions: &[ClientShellAction]) -> (&str, Intent, u16) {
    let [ClientShellAction::Endpoint { request, .. }] = actions else {
        panic!("one isolated request");
    };
    let Method::PaneScrollApplication(params) = &request.method else {
        panic!("application scroll");
    };
    assert_eq!(params.pane_id, "pane_1");
    (&request.id, params.intent, params.count)
}

fn finish(state: &mut ClientShellState, actions: &[ClientShellAction]) -> Vec<ClientShellAction> {
    let (request_id, _, _) = scroll_request(actions);
    state
        .handle_endpoint_result("boot-1", request_id, Ok(ResponseResult::Ok {}))
        .1
}

#[test]
fn scroll_top_and_bottom_follow_effective_agent_precedence() {
    for (effective, display, ctrl) in [
        (Some("claude"), Some("opencode"), true),
        (Some("codex"), None, true),
        (Some("pi"), None, true),
        (Some("opencode"), Some("claude"), false),
        (None, Some("claude"), true),
        (Some("custom"), Some("claude"), true),
        (None, None, false),
    ] {
        let mut state = state(effective, display);
        let first = enter(&mut state);
        assert_eq!(scroll_request(&first.actions).1, Intent::PageUp);
        assert!(finish(&mut state, &first.actions).is_empty());
        // ctrl+n comes right after a jump to the top: after one to the bottom
        // it leaves the mode instead.
        for (code, modifiers, top) in [
            (KeyCode::Char('g'), KeyModifiers::empty(), true),
            (KeyCode::Home, KeyModifiers::empty(), true),
            (KeyCode::Char('n'), KeyModifiers::CONTROL, false),
            (KeyCode::Char('G'), KeyModifiers::SHIFT, false),
            (KeyCode::Char('g'), KeyModifiers::SHIFT, false),
            (KeyCode::End, KeyModifiers::empty(), false),
        ] {
            let outcome = key(&mut state, code, modifiers);
            let expected = match (ctrl, top) {
                (true, true) => Intent::CtrlHome,
                (true, false) => Intent::CtrlEnd,
                (false, true) => Intent::Home,
                (false, false) => Intent::End,
            };
            assert_eq!(scroll_request(&outcome.actions).1, expected);
            assert!(outcome.requests.is_empty(), "never use typed pane input");
            assert!(finish(&mut state, &outcome.actions).is_empty());
        }
    }
}

#[test]
fn scroll_second_ctrl_n_at_the_bottom_leaves_the_mode() {
    let mut state = state(None, None);
    let first = enter(&mut state);
    finish(&mut state, &first.actions);
    let bottom = key(&mut state, KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert_eq!(scroll_request(&bottom.actions).1, Intent::End);
    finish(&mut state, &bottom.actions);
    assert_eq!(state.mode, ClientShellMode::Scroll);
    let out = key(&mut state, KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert!(out.actions.is_empty(), "no second jump");
    assert!(out.requests.is_empty(), "never typed into the app");
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.application_scroll.is_none());
}

#[test]
fn scroll_ctrl_n_after_capital_g_leaves_and_after_a_line_up_jumps_again() {
    for line_up in [false, true] {
        let mut state = state(None, None);
        let first = enter(&mut state);
        finish(&mut state, &first.actions);
        let bottom = key(&mut state, KeyCode::Char('G'), KeyModifiers::SHIFT);
        finish(&mut state, &bottom.actions);
        if line_up {
            let up = key(&mut state, KeyCode::Char('k'), KeyModifiers::empty());
            assert_eq!(scroll_request(&up.actions).1, Intent::WheelUp);
            finish(&mut state, &up.actions);
        }
        let ctrl_n = key(&mut state, KeyCode::Char('n'), KeyModifiers::CONTROL);
        if line_up {
            assert_eq!(scroll_request(&ctrl_n.actions).1, Intent::End);
            finish(&mut state, &ctrl_n.actions);
            assert_eq!(state.mode, ClientShellMode::Scroll);
        } else {
            assert!(ctrl_n.actions.is_empty());
            assert_eq!(state.mode, ClientShellMode::Terminal);
        }
    }
}

#[test]
fn scroll_quick_double_ctrl_n_leaves_only_after_the_jump_lands() {
    let mut state = state(None, None);
    let first = enter(&mut state);
    finish(&mut state, &first.actions);
    let bottom = key(&mut state, KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert_eq!(scroll_request(&bottom.actions).1, Intent::End);
    // The second press comes before the jump is answered: nothing is
    // cancelled and the mode stays until it lands.
    let early = key(&mut state, KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert!(early.actions.is_empty(), "the jump is not cancelled");
    assert_eq!(state.mode, ClientShellMode::Scroll);
    assert!(finish(&mut state, &bottom.actions).is_empty());
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.application_scroll.is_none());
}

#[test]
fn held_scroll_entry_repeats_are_batched_behind_one_request() {
    let mut state = state(None, None);
    key(&mut state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    let first = state.handle_raw_events(vec![RawInputEvent::Key(
        crate::input::TerminalKey::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
            .with_repeat_count(4),
    )]);
    assert_eq!(scroll_request(&first.actions).2, 1);
    let repeated = state.handle_raw_events(vec![RawInputEvent::Key(
        crate::input::TerminalKey::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
            .with_kind(crossterm::event::KeyEventKind::Repeat)
            .with_repeat_count(2),
    )]);
    assert!(repeated.actions.is_empty());
    assert!(repeated.requests.is_empty());
    let next = finish(&mut state, &first.actions);
    let (_, intent, count) = scroll_request(&next);
    assert_eq!((intent, count), (Intent::PageUp, 5));
    assert!(finish(&mut state, &next).is_empty());
}

#[test]
fn scroll_line_keys_are_wheel_intents_and_unrelated_input_is_swallowed() {
    let mut state = state(None, None);
    let first = enter(&mut state);
    finish(&mut state, &first.actions);
    for (code, modifiers, expected) in [
        (KeyCode::Up, KeyModifiers::empty(), Intent::WheelUp),
        (KeyCode::Down, KeyModifiers::empty(), Intent::WheelDown),
        (KeyCode::Char('k'), KeyModifiers::CONTROL, Intent::WheelUp),
        (KeyCode::Char('j'), KeyModifiers::CONTROL, Intent::WheelDown),
    ] {
        let outcome = key(&mut state, code, modifiers);
        assert_eq!(scroll_request(&outcome.actions).1, expected);
        assert!(outcome.requests.is_empty());
        finish(&mut state, &outcome.actions);
    }
    let unrelated = state.handle_raw_events(vec![
        RawInputEvent::Text(crate::input::TextCommit::new("text")),
        RawInputEvent::Paste("paste".into()),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('x'),
            KeyModifiers::empty(),
        )),
        // Ctrl-G was the bottom chord before Ctrl-N took its place.
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('g'),
            KeyModifiers::CONTROL,
        )),
    ]);
    assert!(unrelated.requests.is_empty());
    assert!(unrelated.actions.is_empty());
    assert_eq!(state.mode, ClientShellMode::Scroll);
}

#[test]
fn scroll_exit_cancels_unsent_work_and_ignores_late_completion() {
    for exit in [KeyCode::Esc, KeyCode::Enter, KeyCode::Char('q')] {
        let mut state = state(None, None);
        let first = enter(&mut state);
        key(&mut state, KeyCode::PageDown, KeyModifiers::empty());
        let outcome = key(&mut state, exit, KeyModifiers::empty());
        assert_eq!(state.mode, ClientShellMode::Terminal);
        assert!(state.application_scroll.is_none());
        assert!(outcome.requests.is_empty());
        assert!(matches!(
            outcome.actions.as_slice(),
            [ClientShellAction::CancelQueuedEndpoint { .. }]
        ));
        assert!(finish(&mut state, &first.actions).is_empty());
    }
}

#[test]
fn scroll_focus_loss_and_target_changes_never_type_into_a_new_pane() {
    for change in ["focus", "screen", "outer"] {
        let mut state = state(None, None);
        let first = enter(&mut state);
        key(&mut state, KeyCode::PageDown, KeyModifiers::empty());
        let outcome = if change == "outer" {
            state.handle_raw_events(vec![RawInputEvent::OuterFocusLost])
        } else {
            if change == "focus" {
                let mut projected = state.snapshot.as_deref().unwrap().clone();
                let mut another = projected.panes[0].clone();
                another.pane_id = "pane_2".into();
                projected.panes.push(another);
                projected.focused_pane_id = Some("pane_2".into());
                state.set_snapshot(Box::new(projected));
            } else {
                let mut pane_surface = surface();
                pane_surface.panes[0].alternate_screen_active = false;
                state.set_pane_surface(pane_surface);
            }
            state.handle_raw_events(vec![RawInputEvent::Key(
                crate::input::TerminalKey::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
                    .with_kind(crossterm::event::KeyEventKind::Repeat),
            )])
        };
        assert_eq!(state.mode, ClientShellMode::Terminal);
        assert!(state.application_scroll.is_none());
        assert!(outcome
            .requests
            .iter()
            .all(|request| !matches!(request, ClientMessage::ClientShellPaneInput { .. })));
        assert!(finish(&mut state, &first.actions).is_empty());
        let repeated = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
                .with_kind(crossterm::event::KeyEventKind::Repeat),
        )]);
        assert!(repeated.requests.is_empty());
    }
}

#[test]
fn scroll_missing_method_leaves_other_actions_available() {
    let mut state = state(None, None);
    state.set_endpoint_methods(Some(
        crate::server::client_commands::supported_client_shell_method_names()
            .iter()
            .filter(|method| **method != "pane.scroll_application")
            .map(|method| (*method).to_owned())
            .collect(),
    ));
    key(&mut state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    let outcome = key(&mut state, KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.application_scroll.is_none());
    assert!(outcome.actions.is_empty());
    assert!(state.visible_endpoint_notice.is_some());
    key(&mut state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    key(&mut state, KeyCode::Char('['), KeyModifiers::empty());
    assert_eq!(state.mode, ClientShellMode::Copy);
}

#[test]
fn scroll_instruction_bar_matches_the_fork() {
    let config = ClientShellConfig::from_config(&Config::default());
    let mut buffer = Buffer::empty(Rect::new(0, 0, 120, 3));
    render::render_mode_bar(
        &mut buffer,
        Rect::new(0, 0, 120, 3),
        ClientShellMode::Scroll,
        None,
        None,
        false,
        &config.keybinds,
        &config.palette,
    )
    .unwrap();
    let text: String = (0..120).map(|x| buffer[(x, 2)].symbol()).collect();
    assert!(text.starts_with(
        " SCROLL  ^u/^d page  ^k/^j line  g/G top/bottom  ^e end  q/esc exit  keys scroll the app"
    ));
    assert_eq!(buffer[(0, 2)].bg, config.palette.accent);
}

#[test]
fn scroll_projection_loss_cancels_even_when_focus_or_screen_comes_back() {
    for changed in ["focus", "screen"] {
        let mut state = state(None, None);
        let first = enter(&mut state);
        key(&mut state, KeyCode::PageDown, KeyModifiers::empty());
        if changed == "focus" {
            let before = state.snapshot.as_deref().unwrap().clone();
            let mut away = before.clone();
            let mut another = away.panes[0].clone();
            another.pane_id = "pane_2".into();
            away.panes.push(another);
            away.focused_pane_id = Some("pane_2".into());
            state.set_snapshot(Box::new(away));
            assert_eq!(state.mode, ClientShellMode::Terminal);
            state.set_snapshot(Box::new(before));
        } else {
            let mut lost = surface();
            lost.surface_revision = 2;
            lost.panes[0].alternate_screen_active = false;
            state.set_pane_surface(lost);
            assert_eq!(state.mode, ClientShellMode::Terminal);
            let mut returned = surface();
            returned.surface_revision = 3;
            returned.panes[0].alternate_screen_active = true;
            state.set_pane_surface(returned);
        }
        assert!(state.application_scroll.is_none());
        assert_eq!(state.take_application_scroll_cancellations().len(), 1);
        assert!(finish(&mut state, &first.actions).is_empty());
    }
}

#[test]
fn scroll_held_keys_stay_suppressed_after_boot_or_connection_reset() {
    for reset in ["boot", "generation"] {
        let mut state = state(None, None);
        let first = enter(&mut state);
        let mut projected = state.snapshot.as_deref().unwrap().clone();
        if reset == "boot" {
            projected.boot_id = "boot-2".into();
            state.set_snapshot(Box::new(projected));
        } else {
            state.set_endpoint_snapshot_for_generation(
                &ClientEndpointId::Local,
                2,
                Box::new(projected),
            );
        }
        assert_eq!(state.mode, ClientShellMode::Terminal);
        assert!(state.application_scroll.is_none());
        let repeated = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
                .with_kind(crossterm::event::KeyEventKind::Repeat),
        )]);
        assert!(repeated.requests.is_empty());
        assert!(finish(&mut state, &first.actions).is_empty());
        state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
                .with_kind(crossterm::event::KeyEventKind::Release),
        )]);
        let fresh = key(&mut state, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert!(matches!(
            fresh.requests.as_slice(),
            [ClientMessage::ClientShellPaneInput { .. }]
        ));
    }
}

#[test]
fn legacy_remapped_entry_keeps_fresh_mode_command_semantics() {
    let config: Config = toml::from_str(
        "[keys]\ncopy_mode_half_page_up = \"prefix+ctrl+n\"\nopen_notification_center = \"\"\n",
    )
    .unwrap();
    let mut state = state(None, None);
    state.config.keybinds = config.live_keybinds_with_diagnostics().unwrap().0;
    key(&mut state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    let first = key(&mut state, KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert_eq!(scroll_request(&first.actions).1, Intent::PageUp);
    finish(&mut state, &first.actions);
    // Legacy terminals cannot distinguish a held repeat from a fresh press.
    // A new Press retains the fork's SCROLL chord, rather than stealing Ctrl-N.
    let fresh = key(&mut state, KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert_eq!(scroll_request(&fresh.actions).1, Intent::End);
}

// Fork issue 325: `prefix+shift+u` scrolls to the start of the last answer.
fn last_answer_key(state: &mut ClientShellState) -> ClientShellInput {
    key(state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert!(state.holds_rows());
    key(state, KeyCode::Char('U'), KeyModifiers::SHIFT)
}

fn last_answer_request(actions: &[ClientShellAction]) -> &str {
    let [ClientShellAction::Endpoint { request, .. }] = actions else {
        panic!("one isolated request: {actions:?}");
    };
    let Method::PaneScrollToLastAnswer(target) = &request.method else {
        panic!("last-answer scroll: {:?}", request.method);
    };
    assert_eq!(target.pane_id, "pane_1");
    &request.id
}

#[test]
fn last_answer_key_enters_the_scroll_mode_and_queues_keys_behind_it() {
    let mut state = state(Some("claude"), None);
    let outcome = last_answer_key(&mut state);
    let request_id = last_answer_request(&outcome.actions).to_owned();
    assert!(outcome.requests.is_empty(), "never typed into the app");
    assert_eq!(state.mode, ClientShellMode::Scroll);
    // A page down pressed while the server scrolls waits for it.
    let early = key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert!(early.actions.is_empty());
    let next = state
        .handle_endpoint_result("boot-1", &request_id, Ok(ResponseResult::Ok {}))
        .1;
    assert_eq!(scroll_request(&next).1, Intent::PageDown);
    assert!(finish(&mut state, &next).is_empty());
    assert_eq!(state.mode, ClientShellMode::Scroll);
    state.tick_sort_motion(std::time::Instant::now());
    assert!(!state.holds_rows());
    // From inside the mode the key runs again after the prefix.
    let again = last_answer_key(&mut state);
    last_answer_request(&again.actions);
}

#[test]
fn a_second_last_answer_press_refused_as_busy_keeps_the_scroll_mode() {
    let mut state = state(Some("claude"), None);
    let first = last_answer_key(&mut state);
    let first_id = last_answer_request(&first.actions).to_owned();
    let again = last_answer_key(&mut state);
    let again_id = last_answer_request(&again.actions).to_owned();
    let refused = state
        .handle_endpoint_result(
            "boot-1",
            &again_id,
            Err(ClientShellEndpointError {
                code: Some("answer_scroll_busy".into()),
                message: "another scroll, history read or direct attach is using this pane".into(),
            }),
        )
        .1;
    assert!(refused.is_empty(), "{refused:?}");
    assert_eq!(state.mode, ClientShellMode::Scroll);
    assert!(state.application_scroll.is_some());
    assert!(state.visible_endpoint_notice.is_none());
    let late = state
        .handle_endpoint_result("boot-1", &first_id, Ok(ResponseResult::Ok {}))
        .1;
    assert!(late.is_empty(), "{late:?}");
    assert_eq!(state.mode, ClientShellMode::Scroll);
}

#[test]
fn a_refused_last_answer_scroll_leaves_the_mode() {
    let mut state = state(Some("claude"), None);
    let outcome = last_answer_key(&mut state);
    let request_id = last_answer_request(&outcome.actions).to_owned();
    state.handle_endpoint_result(
        "boot-1",
        &request_id,
        Err(ClientShellEndpointError {
            code: Some("answer_not_found".into()),
            message: "no submitted prompt was found in the transcript".into(),
        }),
    );
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.application_scroll.is_none());
}

#[test]
fn last_answer_key_on_an_ordinary_pane_sends_nothing() {
    let mut state = state(None, None);
    let mut pane_surface = surface();
    pane_surface.panes[0].alternate_screen_active = false;
    state.set_pane_surface(pane_surface);
    let outcome = last_answer_key(&mut state);
    assert!(outcome.actions.is_empty(), "{:?}", outcome.actions);
    assert!(outcome.requests.is_empty());
    assert_eq!(state.mode, ClientShellMode::Terminal);
}

#[test]
fn last_answer_key_is_in_the_help_panel() {
    for (configuration, label) in [
        ("", "prefix+shift+u"),
        ("[keys]\nscroll_to_last_answer = []\n", "unset"),
    ] {
        let config: Config = toml::from_str(configuration).unwrap();
        let state = ClientShellState::new(ClientShellConfig::from_config(&config));
        let groups = crate::input::keybind_help_groups(
            &state.config.keybinds.keybinds,
            &state.config.keybinds.prefix,
        );
        assert!(
            groups
                .iter()
                .flat_map(|(_, rows)| rows)
                .any(|(binding, row)| {
                    binding == label && row.as_ref() == "scroll to last answer (claude)"
                }),
            "{configuration}"
        );
    }
}

// Fork issue 628: no second prefix inside the modes.
#[test]
fn ctrl_e_leaves_the_scroll_mode_and_copy_mode_at_the_bottom() {
    let press =
        |state: &mut ClientShellState| key(state, KeyCode::Char('e'), KeyModifiers::CONTROL);
    let mut state = state(Some("claude"), None);
    enter(&mut state);
    assert_bottom_request(&press(&mut state));
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.application_scroll.is_none());

    assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
    assert_bottom_request(&press(&mut state));
    assert_eq!(state.mode, ClientShellMode::Terminal);

    // Selected text is kept: to the bottom, and still in copy mode.
    assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
    key(&mut state, KeyCode::Char('v'), KeyModifiers::NONE);
    let outcome = press(&mut state);
    assert!(!sent(&outcome.actions)
        .iter()
        .any(|method| matches!(method, Method::PaneScrollToBottom(_))));
    assert_eq!(state.mode, ClientShellMode::Copy);
    let copy_mode = state.copy_mode.as_ref().unwrap();
    assert!(copy_mode.selection.is_some());
    assert_eq!(copy_mode.offset_from_bottom, 0);
}

// Fork issue 624: `prefix+ctrl+e` takes the pane to its bottom.
fn bottom_key(state: &mut ClientShellState) -> ClientShellInput {
    key(state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    key(state, KeyCode::Char('e'), KeyModifiers::CONTROL)
}

/// The methods of the requests, without the cancelled ones.
fn sent(actions: &[ClientShellAction]) -> Vec<&Method> {
    actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => Some(&request.method),
            _ => None,
        })
        .collect()
}

fn assert_bottom_request(outcome: &ClientShellInput) {
    let methods = sent(&outcome.actions);
    let Some(Method::PaneScrollToBottom(target)) = methods.last() else {
        panic!("scroll to bottom last: {methods:?}");
    };
    assert_eq!(target.pane_id, "pane_1");
    assert!(outcome.requests.is_empty(), "never typed into the app");
}

#[test]
fn the_bottom_key_asks_the_server_and_opens_no_mode() {
    for agent in [Some("claude"), None] {
        let mut state = state(agent, None);
        let outcome = bottom_key(&mut state);
        assert_bottom_request(&outcome);
        assert_eq!(sent(&outcome.actions).len(), 1);
        assert_eq!(state.mode, ClientShellMode::Terminal);
    }
    // Without the prefix the key is the app's.
    let mut state = state(Some("claude"), None);
    let plain = key(&mut state, KeyCode::Char('e'), KeyModifiers::CONTROL);
    assert!(plain.actions.is_empty());
    assert!(matches!(
        plain.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { .. }]
    ));
}

#[test]
fn a_direct_bottom_key_works_from_the_scroll_mode_and_copy_mode_and_leaves_them() {
    let config: Config =
        toml::from_str("[keys]\nscroll_to_bottom = [\"prefix+ctrl+e\", \"alt+e\"]\n").unwrap();
    let keybinds = config.live_keybinds_with_diagnostics().unwrap().0;
    let mut state = state(Some("claude"), None);
    state.config.keybinds = keybinds;
    let press = |state: &mut ClientShellState| key(state, KeyCode::Char('e'), KeyModifiers::ALT);
    assert_bottom_request(&press(&mut state));

    enter(&mut state);
    assert_bottom_request(&press(&mut state));
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.application_scroll.is_none());

    assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
    let outcome = press(&mut state);
    assert_bottom_request(&outcome);
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.copy_mode.is_none());

    // In a search the keys are text.
    assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
    key(&mut state, KeyCode::Char('/'), KeyModifiers::NONE);
    assert!(sent(&press(&mut state).actions).is_empty());
    assert_eq!(state.mode, ClientShellMode::Copy);
}

#[test]
fn the_bottom_key_does_not_go_back_to_where_copy_mode_began() {
    let mut state = state(None, None);
    assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
    state.copy_mode.as_mut().unwrap().entry_offset_from_bottom = 7;
    let outcome = bottom_key(&mut state);
    assert_bottom_request(&outcome);
    for method in sent(&outcome.actions) {
        if let Method::PaneScroll(params) = method {
            assert!(!format!("{params:?}").contains('7'), "{params:?}");
        }
    }
    assert!(state.copy_mode.is_none());
}

#[test]
fn the_bottom_key_is_in_the_help_panel() {
    let state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let groups = crate::input::keybind_help_groups(
        &state.config.keybinds.keybinds,
        &state.config.keybinds.prefix,
    );
    assert!(groups
        .iter()
        .flat_map(|(_, rows)| rows)
        .any(|(binding, row)| binding == "prefix+ctrl+e" && row.as_ref() == "scroll to bottom"));
}
