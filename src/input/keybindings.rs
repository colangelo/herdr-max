use crossterm::event::KeyCode;

use crate::config::{CustomCommandKeybind, Keybinds};

use super::TerminalKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeybindDispatch {
    Direct,
    Prefix,
}

#[derive(Debug, Clone)]
pub(crate) enum KeybindMatch {
    Action(KeybindAction),
    Command(CustomCommandKeybind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeybindAction {
    NewWorkspace,
    NewWorktree,
    OpenWorktree,
    RemoveWorktree,
    RenameWorkspace,
    TogglePinWorkspace,
    /// Open the space icon and colour picker (fork issue 528).
    WorkspaceAppearance,
    TogglePinAgent,
    MarkAllRead,
    CloseWorkspace,
    SwitchWorkspace(usize),
    SwitchTab(usize),
    FocusAgent(usize),
    /// The superspace at this place. `all` has its own action.
    SwitchSuperspace(usize),
    SwitchSuperspaceAll,
    PreviousSuperspace,
    NextSuperspace,
    SuperspacePicker,
    /// Open the form that adds a machine to this window (fork issue 653).
    AddMachine,
    AddSuperspace,
    WorkspacePicker,
    PreviousWorkspace,
    NextWorkspace,
    PreviousAgent,
    NextAgent,
    ToggleIdleAgents,
    NewTab,
    RenameTab,
    PreviousTab,
    NextTab,
    MoveTabPrevious,
    MoveTabNext,
    CloseTab,
    RenamePane,
    BreakPane,
    MovePaneToTab,
    MovePaneNextTab,
    MovePanePrevTab,
    FocusPaneLeft,
    FocusPaneDown,
    FocusPaneUp,
    FocusPaneRight,
    SwapPaneLeft,
    SwapPaneDown,
    SwapPaneUp,
    SwapPaneRight,
    SplitVertical,
    SplitHorizontal,
    ClosePane,
    RespawnPane,
    OpenPaneTodos,
    AddPaneTodo,
    OpenTodoBoard,
    OpenWorkPanel,
    CommandPalette,
    SidebarSearch,
    EditScrollback,
    ClearPane,
    ClearScrollback,
    BalancePanes,
    NextLayout,
    ToggleSyncPanes,
    RedrawPanes,
    TogglePaneSync,
    CopyMode,
    CopyModePageUp,
    CopyModeHalfPageUp,
    CopyModeLineUp,
    CopyModePageDown,
    CopyModeHalfPageDown,
    CopyModeLineDown,
    ScrollToLastAnswer,
    ScrollToBottom,
    Zoom,
    EnterResizeMode,
    ResizePaneLeft,
    ResizePaneDown,
    ResizePaneUp,
    ResizePaneRight,
    ToggleSidebar,
    CyclePaneNext,
    CyclePanePrevious,
    LastPane,
    DisplayPanes,
    InfoMode,
    PeekWorkspaceZero,
    Help,
    Settings,
    ReloadConfig,
    OpenNotificationTarget,
    OpenNotificationCenter,
    Detach,
    OpenNavigator,
}

pub(crate) fn resolve_direct_binding(
    keybinds: &Keybinds,
    key: &TerminalKey,
) -> Option<KeybindMatch> {
    resolve_exact_binding(keybinds, key, KeybindDispatch::Direct)
}

pub(crate) fn resolve_prefix_binding(
    keybinds: &Keybinds,
    key: &TerminalKey,
) -> Option<KeybindMatch> {
    resolve_exact_binding(keybinds, key, KeybindDispatch::Prefix).or_else(|| {
        generated_character_key(key).and_then(|generated_key| {
            resolve_exact_binding(keybinds, &generated_key, KeybindDispatch::Prefix)
        })
    })
}

pub(crate) fn resolve_non_indexed_action(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<KeybindAction> {
    for (bindings, action) in [
        (&keybinds.help, KeybindAction::Help),
        (&keybinds.display_panes, KeybindAction::DisplayPanes),
        (&keybinds.info_mode, KeybindAction::InfoMode),
        (
            &keybinds.peek_workspace_zero,
            KeybindAction::PeekWorkspaceZero,
        ),
        (&keybinds.settings, KeybindAction::Settings),
        (&keybinds.workspace_picker, KeybindAction::WorkspacePicker),
        (&keybinds.new_workspace, KeybindAction::NewWorkspace),
        (&keybinds.new_worktree, KeybindAction::NewWorktree),
        (&keybinds.open_worktree, KeybindAction::OpenWorktree),
        (&keybinds.remove_worktree, KeybindAction::RemoveWorktree),
        (&keybinds.rename_workspace, KeybindAction::RenameWorkspace),
        (
            &keybinds.toggle_pin_workspace,
            KeybindAction::TogglePinWorkspace,
        ),
        (
            &keybinds.workspace_appearance,
            KeybindAction::WorkspaceAppearance,
        ),
        (&keybinds.toggle_pin_agent, KeybindAction::TogglePinAgent),
        (&keybinds.mark_all_read, KeybindAction::MarkAllRead),
        (&keybinds.close_workspace, KeybindAction::CloseWorkspace),
        (
            &keybinds.previous_workspace,
            KeybindAction::PreviousWorkspace,
        ),
        (&keybinds.next_workspace, KeybindAction::NextWorkspace),
        (&keybinds.previous_agent, KeybindAction::PreviousAgent),
        (&keybinds.next_agent, KeybindAction::NextAgent),
        (
            &keybinds.toggle_idle_agents,
            KeybindAction::ToggleIdleAgents,
        ),
        (&keybinds.superspace_picker, KeybindAction::SuperspacePicker),
        (
            &keybinds.previous_superspace,
            KeybindAction::PreviousSuperspace,
        ),
        (&keybinds.next_superspace, KeybindAction::NextSuperspace),
        (
            &keybinds.switch_superspace_all,
            KeybindAction::SwitchSuperspaceAll,
        ),
        (&keybinds.add_machine, KeybindAction::AddMachine),
        (&keybinds.add_superspace, KeybindAction::AddSuperspace),
        (&keybinds.new_tab, KeybindAction::NewTab),
        (&keybinds.rename_tab, KeybindAction::RenameTab),
        (&keybinds.previous_tab, KeybindAction::PreviousTab),
        (&keybinds.next_tab, KeybindAction::NextTab),
        (&keybinds.move_tab_previous, KeybindAction::MoveTabPrevious),
        (&keybinds.move_tab_next, KeybindAction::MoveTabNext),
        (&keybinds.close_tab, KeybindAction::CloseTab),
        (&keybinds.rename_pane, KeybindAction::RenamePane),
        (&keybinds.break_pane, KeybindAction::BreakPane),
        (&keybinds.move_pane_to_tab, KeybindAction::MovePaneToTab),
        (&keybinds.move_pane_next_tab, KeybindAction::MovePaneNextTab),
        (&keybinds.move_pane_prev_tab, KeybindAction::MovePanePrevTab),
        (&keybinds.edit_scrollback, KeybindAction::EditScrollback),
        (&keybinds.clear_pane, KeybindAction::ClearPane),
        (&keybinds.clear_scrollback, KeybindAction::ClearScrollback),
        (&keybinds.balance_panes, KeybindAction::BalancePanes),
        (&keybinds.next_layout, KeybindAction::NextLayout),
        (&keybinds.toggle_sync_panes, KeybindAction::ToggleSyncPanes),
        (&keybinds.redraw_panes, KeybindAction::RedrawPanes),
        (&keybinds.toggle_pane_sync, KeybindAction::TogglePaneSync),
        (&keybinds.copy_mode, KeybindAction::CopyMode),
        (&keybinds.copy_mode_page_up, KeybindAction::CopyModePageUp),
        (
            &keybinds.copy_mode_half_page_up,
            KeybindAction::CopyModeHalfPageUp,
        ),
        (&keybinds.copy_mode_line_up, KeybindAction::CopyModeLineUp),
        (
            &keybinds.copy_mode_page_down,
            KeybindAction::CopyModePageDown,
        ),
        (
            &keybinds.copy_mode_half_page_down,
            KeybindAction::CopyModeHalfPageDown,
        ),
        (
            &keybinds.copy_mode_line_down,
            KeybindAction::CopyModeLineDown,
        ),
        (
            &keybinds.scroll_to_last_answer,
            KeybindAction::ScrollToLastAnswer,
        ),
        (&keybinds.scroll_to_bottom, KeybindAction::ScrollToBottom),
        (&keybinds.focus_pane_left, KeybindAction::FocusPaneLeft),
        (&keybinds.focus_pane_down, KeybindAction::FocusPaneDown),
        (&keybinds.focus_pane_up, KeybindAction::FocusPaneUp),
        (&keybinds.focus_pane_right, KeybindAction::FocusPaneRight),
        (&keybinds.swap_pane_left, KeybindAction::SwapPaneLeft),
        (&keybinds.swap_pane_down, KeybindAction::SwapPaneDown),
        (&keybinds.swap_pane_up, KeybindAction::SwapPaneUp),
        (&keybinds.swap_pane_right, KeybindAction::SwapPaneRight),
        (&keybinds.last_pane, KeybindAction::LastPane),
        (&keybinds.cycle_pane_next, KeybindAction::CyclePaneNext),
        (
            &keybinds.cycle_pane_previous,
            KeybindAction::CyclePanePrevious,
        ),
        (&keybinds.split_vertical, KeybindAction::SplitVertical),
        (&keybinds.split_horizontal, KeybindAction::SplitHorizontal),
        (&keybinds.close_pane, KeybindAction::ClosePane),
        (&keybinds.respawn_pane, KeybindAction::RespawnPane),
        (&keybinds.open_pane_todos, KeybindAction::OpenPaneTodos),
        (&keybinds.add_pane_todo, KeybindAction::AddPaneTodo),
        (&keybinds.open_todo_board, KeybindAction::OpenTodoBoard),
        (&keybinds.open_work_panel, KeybindAction::OpenWorkPanel),
        (&keybinds.command_palette, KeybindAction::CommandPalette),
        (&keybinds.sidebar_search, KeybindAction::SidebarSearch),
        (
            &keybinds.switch_workspace_zero,
            KeybindAction::SwitchWorkspace(crate::config::ZERO_SPACE_INDEX),
        ),
        (&keybinds.zoom, KeybindAction::Zoom),
        (&keybinds.resize_mode, KeybindAction::EnterResizeMode),
        (&keybinds.resize_pane_left, KeybindAction::ResizePaneLeft),
        (&keybinds.resize_pane_down, KeybindAction::ResizePaneDown),
        (&keybinds.resize_pane_up, KeybindAction::ResizePaneUp),
        (&keybinds.resize_pane_right, KeybindAction::ResizePaneRight),
        (&keybinds.toggle_sidebar, KeybindAction::ToggleSidebar),
        (&keybinds.reload_config, KeybindAction::ReloadConfig),
        (
            &keybinds.open_notification_target,
            KeybindAction::OpenNotificationTarget,
        ),
        (
            &keybinds.open_notification_center,
            KeybindAction::OpenNotificationCenter,
        ),
        (&keybinds.detach, KeybindAction::Detach),
        (&keybinds.goto, KeybindAction::OpenNavigator),
    ] {
        if action_matches(bindings, key, dispatch) {
            return Some(action);
        }
    }
    None
}

pub(crate) fn resolve_custom_command(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<CustomCommandKeybind> {
    keybinds
        .custom_commands
        .iter()
        .find(|binding| match dispatch {
            KeybindDispatch::Direct => binding.bindings.matches_direct_key(key),
            KeybindDispatch::Prefix => binding.bindings.matches_prefix_key(key),
        })
        .cloned()
}

pub(crate) fn resolve_indexed_action(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<KeybindAction> {
    let actual_modifiers = crate::config::normalize_key_combo((key.code, key.modifiers)).1;

    for exact_modifiers in [true, false] {
        let trigger_matches = |binding: &crate::config::IndexedKeybind| {
            let dispatch_matches = match dispatch {
                KeybindDispatch::Direct => binding.trigger.is_direct(),
                KeybindDispatch::Prefix => binding.trigger.is_prefix(),
            };
            let expected_modifiers = crate::config::normalize_key_combo(binding.trigger.combo()).1;
            dispatch_matches && (actual_modifiers == expected_modifiers) == exact_modifiers
        };

        for binding in &keybinds.switch_tab {
            if trigger_matches(binding) {
                if let Some(index) = binding.matched_index(key) {
                    return Some(KeybindAction::SwitchTab(index));
                }
            }
        }
        for binding in &keybinds.switch_workspace {
            if trigger_matches(binding) {
                if let Some(index) = binding.matched_index(key) {
                    return Some(KeybindAction::SwitchWorkspace(index));
                }
            }
        }
        for binding in &keybinds.focus_agent {
            if trigger_matches(binding) {
                if let Some(index) = binding.matched_index(key) {
                    return Some(KeybindAction::FocusAgent(index));
                }
            }
        }
        for binding in &keybinds.switch_superspace {
            if trigger_matches(binding) {
                if let Some(index) = binding.matched_index(key) {
                    return Some(KeybindAction::SwitchSuperspace(index));
                }
            }
        }
    }

    None
}

fn resolve_exact_binding(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<KeybindMatch> {
    resolve_non_indexed_action(keybinds, key, dispatch)
        .map(KeybindMatch::Action)
        .or_else(|| resolve_custom_command(keybinds, key, dispatch).map(KeybindMatch::Command))
        .or_else(|| resolve_indexed_action(keybinds, key, dispatch).map(KeybindMatch::Action))
}

fn generated_character_key(key: &TerminalKey) -> Option<TerminalKey> {
    let mut characters = key.generated_text.as_deref()?.chars();
    let character = characters.next()?;
    if character.is_control() || characters.next().is_some() {
        return None;
    }
    Some(TerminalKey::new(
        KeyCode::Char(character),
        crossterm::event::KeyModifiers::empty(),
    ))
}

fn action_matches(
    bindings: &crate::config::ActionKeybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> bool {
    match dispatch {
        KeybindDispatch::Direct => bindings.matches_direct_key(key),
        KeybindDispatch::Prefix => bindings.matches_prefix_key(key),
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    #[test]
    fn the_keys_of_the_superspaces_are_unset_and_can_be_bound() {
        let unset = crate::config::Config::default().keybinds();
        assert!(unset.switch_superspace.is_empty());
        for bindings in [
            &unset.superspace_picker,
            &unset.previous_superspace,
            &unset.next_superspace,
            &unset.switch_superspace_all,
        ] {
            assert!(bindings.bindings.is_empty());
        }
        let config: crate::config::Config = toml::from_str(
            r#"
[keys]
superspace_picker = "prefix+ctrl+o"
previous_superspace = "alt+comma"
next_superspace = "alt+period"
switch_superspace = "alt+1..9"
switch_superspace_all = "alt+0"
"#,
        )
        .unwrap();
        let diagnostics = config.collect_diagnostics();
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let keybinds = config.keybinds();
        let alt = |key| TerminalKey::new(KeyCode::Char(key), KeyModifiers::ALT);
        for (key, action) in [
            ('1', KeybindAction::SwitchSuperspace(0)),
            ('9', KeybindAction::SwitchSuperspace(8)),
            ('0', KeybindAction::SwitchSuperspaceAll),
            (',', KeybindAction::PreviousSuperspace),
            ('.', KeybindAction::NextSuperspace),
        ] {
            assert!(
                matches!(
                    resolve_direct_binding(&keybinds, &alt(key)),
                    Some(KeybindMatch::Action(found)) if found == action
                ),
                "{key}"
            );
        }
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('o'), KeyModifiers::CONTROL)
            ),
            Some(KeybindMatch::Action(KeybindAction::SuperspacePicker))
        ));
    }

    #[test]
    fn clear_pane_is_unbound_by_default_and_configurable() {
        assert!(crate::config::Config::default()
            .keybinds()
            .clear_pane
            .bindings
            .is_empty());
        let config: crate::config::Config =
            toml::from_str("[keys]\nclear_pane = [\"super+k\", \"prefix+ctrl+k\"]").unwrap();
        assert!(config.collect_diagnostics().is_empty());
        let keybinds = config.keybinds();
        assert!(matches!(
            resolve_direct_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::SUPER)
            ),
            Some(KeybindMatch::Action(KeybindAction::ClearPane))
        ));
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::CONTROL)
            ),
            Some(KeybindMatch::Action(KeybindAction::ClearPane))
        ));
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::SHIFT)
            ),
            Some(KeybindMatch::Action(KeybindAction::SwapPaneUp))
        ));
    }

    #[test]
    fn one_shared_resolver_handles_direct_prefix_and_indexed_bindings() {
        let keybinds = Keybinds {
            next_tab: crate::config::ActionKeybinds::direct("ctrl+n"),
            ..Keybinds::default()
        };

        let direct = TerminalKey::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert!(matches!(
            resolve_direct_binding(&keybinds, &direct),
            Some(KeybindMatch::Action(KeybindAction::NextTab))
        ));

        let help = TerminalKey::new(KeyCode::Char('?'), KeyModifiers::empty());
        assert!(matches!(
            resolve_prefix_binding(&keybinds, &help),
            Some(KeybindMatch::Action(KeybindAction::Help))
        ));

        let one = TerminalKey::new(KeyCode::Char('1'), KeyModifiers::empty());
        assert!(matches!(
            resolve_prefix_binding(&keybinds, &one),
            Some(KeybindMatch::Action(KeybindAction::SwitchTab(0)))
        ));
    }

    #[test]
    fn prefix_resolution_uses_shared_generated_character_fallback() {
        let keybinds = Keybinds::default();
        let key = TerminalKey::new(KeyCode::Char('/'), KeyModifiers::SHIFT)
            .with_generated_text(Some("?".to_owned()));

        assert!(matches!(
            resolve_prefix_binding(&keybinds, &key),
            Some(KeybindMatch::Action(KeybindAction::Help))
        ));
    }
}
