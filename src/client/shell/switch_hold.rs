//! Keys typed while a switch is under way (fork issue 682), also to another machine (666),
//! and shortcuts for the place it leads to (720).
//!
//! A window knows which pane has the focus from the last data of the server. Between a
//! switch and the data that shows it, a key would carry the address of the pane the person
//! left. So from the start of a switch what is typed is held, as the events themselves and
//! with no address. When the switch is done they go through the usual path, which looks the
//! address up then. When it cannot be done they are dropped, all of them, and the person is
//! told. They never reach another pane.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossterm::event::KeyEventKind;

use super::input::LOCAL_INPUT_SOURCE;
use super::*;
use crate::api::schema::{Method, ResponseResult};
use crate::input::{InputLease, InputLeaseKey, KeybindAction, KeybindMatch, TerminalKey};
use crate::raw_input::RawInputEvent;

/// An Enter that arrives later than this would surprise.
const HELD_FOR_AT_MOST: Duration = Duration::from_secs(2);
const MAX_HELD_EVENTS: usize = 256;
const OFFLINE: &str = "The machine is not connected.";
/// The server takes no more in one message.
const MAX_HELD_BYTES: usize = 1024 * 1024;

/// What has the focus once the switch is done.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum SwitchTarget {
    Workspace(String),
    Tab(String),
    Pane(String),
    /// The server picks it, or makes it: its answer names the pane.
    NamedByAnswer,
    /// Another popup than this one, or none.
    PopupOtherThan(Option<String>),
    /// Whatever has the focus on that machine.
    Machine,
}

/// How far the window's loop is with the machine on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MachineChange {
    /// None runs, and the machine on screen takes input.
    Over,
    UnderWay,
    /// None runs, and the machine on screen takes no input.
    Offline,
}

/// The program that the keys are for. Pane ids are only good on their own machine.
#[derive(PartialEq, Eq)]
struct Address {
    boot_id: String,
    pane_id: String,
    terminal_id: Option<String>,
}

struct Switch {
    endpoint_id: ClientEndpointId,
    /// None while the window's loop goes there: to another machine, or to a place of this
    /// one when there is a second machine in the list. The loop may still ask this one.
    request_id: Option<String>,
    target: SwitchTarget,
    /// The loop was on its way to another machine when this one, on screen, was asked for.
    turned_back: bool,
    /// What the loop's first picture of the target has the focus on.
    address: Option<Address>,
    /// When the server said yes to this very request. Until then the data can show the
    /// target from before, or on its way to somewhere else.
    answered: Option<Instant>,
}

/// The switch under way and what was typed since. It is never printed: what a person types
/// can be a password.
#[derive(Default)]
pub(super) struct SwitchHold {
    under_way: Option<Switch>,
    refused: Option<String>,
    /// Each with the time it was typed.
    held: VecDeque<(Instant, RawInputEvent)>,
    bytes: usize,
    /// Something typed during this switch was dropped. What follows belongs to it: a text
    /// must not arrive without its start.
    dropping: bool,
    /// The notice of a drop is not on screen yet.
    unsaid: bool,
    replaying: bool,
}

impl SwitchHold {
    fn forget(&mut self) -> usize {
        self.bytes = 0;
        std::mem::take(&mut self.held).len()
    }
}

enum Progress {
    Waiting,
    Done,
    Failed(String),
}

/// The target of a request that moves the focus of this window.
pub(super) fn switch_target(method: &Method) -> Option<SwitchTarget> {
    Some(match method {
        Method::WorkspaceFocus(target) => SwitchTarget::Workspace(target.workspace_id.clone()),
        Method::TabFocus(target) => SwitchTarget::Tab(target.tab_id.clone()),
        Method::PaneFocus(target) => SwitchTarget::Pane(target.pane_id.clone()),
        Method::PaneFocusDirection(_) => SwitchTarget::NamedByAnswer,
        Method::WorkspaceCreate(params) if params.focus => SwitchTarget::NamedByAnswer,
        Method::TabCreate(params) if params.focus => SwitchTarget::NamedByAnswer,
        Method::PaneSplit(params) if params.focus => SwitchTarget::NamedByAnswer,
        Method::PaneMove(params) if params.focus => SwitchTarget::NamedByAnswer,
        _ => return None,
    })
}

/// The same for a place that the window's loop goes to.
pub(super) fn place_target(target: &ClientEndpointFocusTarget) -> SwitchTarget {
    match target {
        ClientEndpointFocusTarget::Workspace(id) => SwitchTarget::Workspace(id.clone()),
        ClientEndpointFocusTarget::Tab(id) => SwitchTarget::Tab(id.clone()),
        ClientEndpointFocusTarget::Pane(id) => SwitchTarget::Pane(id.clone()),
        #[cfg(windows)]
        ClientEndpointFocusTarget::Notification { pane_id, .. } => {
            SwitchTarget::Pane(pane_id.clone())
        }
    }
}

fn pane_named_by(result: &ResponseResult) -> Option<String> {
    Some(match result {
        ResponseResult::PaneFocusDirection { focus } => focus
            .focused_pane_id
            .as_ref()
            .unwrap_or(&focus.source_pane_id)
            .clone(),
        ResponseResult::WorkspaceCreated { root_pane, .. }
        | ResponseResult::TabCreated { root_pane, .. } => root_pane.pane_id.clone(),
        ResponseResult::PaneInfo { pane } => pane.pane_id.clone(),
        ResponseResult::PaneMove { move_result } => move_result.pane.pane_id.clone(),
        _ => return None,
    })
}

/// Whether `release` can be of the press `press`: "A" can be released as "a".
fn is_release_of(release: &TerminalKey, press: &TerminalKey) -> bool {
    let lease = |key| InputLeaseKey::new(LOCAL_INPUT_SOURCE, key);
    if lease(release) == lease(press) {
        return true;
    }
    let (KeyCode::Char(up), KeyCode::Char(down)) = (release.code, press.code) else {
        return false;
    };
    up.to_lowercase().eq(down.to_lowercase()) || release.shifted_codepoint == Some(u32::from(down))
}

impl ClientShellState {
    pub(crate) fn switch_under_way(&self) -> bool {
        self.switch_hold.under_way.is_some()
    }

    /// Whether the switch under way is one that the window's loop makes, and has not asked
    /// the machine on screen for.
    pub(crate) fn switch_goes_by_the_loop(&self) -> bool {
        let switch = self.switch_hold.under_way.as_ref();
        switch.is_some_and(|switch| switch.request_id.is_none())
    }

    /// Whether the window's loop is leaving the machine on screen, or turning back to it. A
    /// place on it is for the loop then: as a request it would not stop the loop.
    pub(super) fn leaves_this_machine(&self) -> bool {
        let switch = self.switch_hold.under_way.as_ref();
        switch.is_some_and(|switch| {
            switch.request_id.is_none()
                && (switch.turned_back || switch.endpoint_id != self.active_endpoint_id)
        })
    }

    // ---- the switch

    /// The window's loop goes to `endpoint_id`, and to `target` on it.
    pub(super) fn go_to_machine(
        &mut self,
        endpoint_id: ClientEndpointId,
        target: Option<ClientEndpointFocusTarget>,
        outcome: &mut ClientShellInput,
    ) {
        let place = target.as_ref().map_or(SwitchTarget::Machine, place_target);
        self.begin_switch(&endpoint_id, place, None);
        outcome.actions.push(ClientShellAction::ActivateEndpoint {
            endpoint_id,
            target,
        });
    }

    /// The window cannot go to `endpoint_id` now: what comes with the click that asked for
    /// it is not for the pane on screen.
    pub(super) fn refuse_switch(&mut self, endpoint_id: &ClientEndpointId, target: SwitchTarget) {
        self.begin_switch(endpoint_id, target, None);
        if self.switch_under_way() {
            let label = self.endpoint_label(endpoint_id).to_owned();
            self.switch_hold.refused = Some(format!("{label} is not ready."));
        }
    }

    /// `request_id` asks the server for `target`; without one the window's loop will ask. A
    /// second click on the same target is the same switch; another target takes its place,
    /// and what was typed for the first is gone.
    pub(super) fn begin_switch(
        &mut self,
        endpoint_id: &ClientEndpointId,
        target: SwitchTarget,
        request_id: Option<&str>,
    ) {
        let under_way = self.switch_hold.under_way.as_mut();
        let same = under_way
            .filter(|switch| switch.target == target && switch.endpoint_id == *endpoint_id);
        if let Some(switch) = same.filter(|_| target != SwitchTarget::NamedByAnswer) {
            if switch.request_id.is_none() {
                switch.request_id = request_id.map(str::to_owned);
            }
            return;
        }
        // The data can only be trusted to show where the focus is when nothing moves it.
        let here = *endpoint_id == self.active_endpoint_id;
        if here && !self.switch_under_way() && self.has_focus(&target) {
            return;
        }
        if !self.switch_hold.replaying {
            self.drop_held_keys("You went somewhere else before they could be sent.");
        }
        let turned_back = here && request_id.is_none() && self.leaves_this_machine();
        self.switch_hold.dropping = false;
        self.switch_hold.refused = None;
        self.switch_hold.under_way = Some(Switch {
            endpoint_id: endpoint_id.clone(),
            request_id: request_id.map(str::to_owned),
            target,
            turned_back,
            address: None,
            answered: None,
        });
    }

    /// The server's answer to `request_id`, before anything else is done with it.
    pub(super) fn note_switch_answer(
        &mut self,
        request_id: &str,
        result: &Result<ResponseResult, ClientShellEndpointError>,
    ) {
        let hold = &mut self.switch_hold;
        let Some(switch) = hold
            .under_way
            .as_mut()
            .filter(|switch| switch.request_id.as_deref() == Some(request_id))
        else {
            return;
        };
        match result {
            Ok(result) => {
                switch.answered = Some(Instant::now());
                if switch.target == SwitchTarget::NamedByAnswer {
                    match pane_named_by(result) {
                        Some(pane_id) => switch.target = SwitchTarget::Pane(pane_id),
                        None => hold.refused = Some("The server did not say where it went.".into()),
                    }
                }
            }
            Err(error) => hold.refused = Some(error.message.clone()),
        }
    }

    fn has_focus(&self, target: &SwitchTarget) -> bool {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return false;
        };
        match target {
            SwitchTarget::Workspace(id) => snapshot.focused_workspace_id.as_ref() == Some(id),
            SwitchTarget::Tab(id) => snapshot.focused_tab_id.as_ref() == Some(id),
            SwitchTarget::Pane(id) => snapshot.focused_pane_id.as_ref() == Some(id),
            SwitchTarget::NamedByAnswer => false,
            SwitchTarget::PopupOtherThan(before) => self.popup_terminal_id != *before,
            SwitchTarget::Machine => snapshot.focused_pane_id.is_some(),
        }
    }

    /// The picture on screen is of the pane with the focus. Some keys are read by what it
    /// shows: an Esc over a scrolled pane, for one.
    fn focused_pane_is_drawn(&self) -> bool {
        let (Some(snapshot), Some(surface)) = (self.snapshot.as_deref(), &self.pane_surface) else {
            return false;
        };
        let focused = snapshot.focused_pane_id.as_deref();
        surface.boot_id == snapshot.boot_id
            && self.pane_surface_generation == self.active_snapshot_generation
            && (surface.panes.iter()).any(|pane| pane.focused && focused == Some(&*pane.pane_id))
    }

    fn address_on_screen(&self) -> Option<Address> {
        let snapshot = self.snapshot.as_deref()?;
        let pane_id = snapshot.focused_pane_id.clone()?;
        let there = self.endpoint_input_target(&self.active_endpoint_id);
        Some(Address {
            boot_id: snapshot.boot_id.clone(),
            terminal_id: there
                .and_then(|there| there.pane_terminals)
                .and_then(|mut terminals| terminals.remove(&pane_id)),
            pane_id,
        })
    }

    /// The loop's picture of the target is there before its input is: what has the focus in
    /// the first one is what the person sees and types for.
    fn note_address(&mut self) {
        let Some(switch) = &self.switch_hold.under_way else {
            return;
        };
        if switch.request_id.is_some()
            || switch.address.is_some()
            || switch.endpoint_id != self.active_endpoint_id
            || !self.has_focus(&switch.target)
            || !self.focused_pane_is_drawn()
        {
            return;
        }
        let address = self.address_on_screen();
        if let Some(switch) = self.switch_hold.under_way.as_mut() {
            switch.address = address;
        }
    }

    /// How far a switch is that the window's loop makes.
    fn machine_progress(&self, switch: &Switch, change: MachineChange) -> Progress {
        let failed = |reason: &str| Progress::Failed(reason.to_owned());
        if change == MachineChange::UnderWay {
            return Progress::Waiting;
        }
        if switch.endpoint_id != self.active_endpoint_id {
            return failed("That machine could not be reached.");
        }
        if change == MachineChange::Offline {
            return failed(OFFLINE);
        }
        if switch.address.is_none() || switch.address != self.address_on_screen() {
            return failed("Another pane has the focus there now.");
        }
        Progress::Done
    }

    fn switch_progress(&self, switch: &Switch, change: MachineChange, now: Instant) -> Progress {
        if let Some(reason) = &self.switch_hold.refused {
            return Progress::Failed(reason.clone());
        }
        let Some(request_id) = &switch.request_id else {
            return self.machine_progress(switch, change);
        };
        let Some(answered) = switch.answered else {
            // Its request ended with no word: the machine restarted, or is another one now.
            return if self.pending_requests.contains_key(request_id) {
                Progress::Waiting
            } else {
                Progress::Failed("The machine did not answer.".into())
            };
        };
        let popup = matches!(switch.target, SwitchTarget::PopupOtherThan(_));
        if self.has_focus(&switch.target) && (popup || self.focused_pane_is_drawn()) {
            return match change {
                MachineChange::Over => Progress::Done,
                MachineChange::UnderWay => Progress::Waiting,
                MachineChange::Offline => Progress::Failed(OFFLINE.into()),
            };
        }
        if popup && !self.popup_pending {
            return Progress::Failed("No popup opened.".into());
        }
        if now.saturating_duration_since(answered) >= HELD_FOR_AT_MOST {
            return Progress::Failed("The pane did not show in time.".into());
        }
        Progress::Waiting
    }

    /// Looks how far the switch is. Returns what the held keys do, in order, once it is done.
    pub(crate) fn settle_switch(
        &mut self,
        change: MachineChange,
        now: Instant,
    ) -> Vec<ClientShellInput> {
        self.note_address();
        let Some(switch) = &self.switch_hold.under_way else {
            return Vec::new();
        };
        let progress = self.switch_progress(switch, change, now);
        let mut outcomes = Vec::new();
        match progress {
            Progress::Waiting => {
                let oldest = self.switch_hold.held.front().map(|(at, _)| *at);
                if oldest.is_some_and(|at| now.saturating_duration_since(at) >= HELD_FOR_AT_MOST) {
                    self.drop_held_keys("It took too long to get there.");
                }
            }
            Progress::Failed(reason) => {
                self.drop_held_keys(&reason);
                self.end_switch();
            }
            Progress::Done => {
                self.end_switch();
                outcomes = self.replay_held_keys();
            }
        }
        // Also of a drop by a key or a click since the last look: the screen can be frozen for
        // the change of machine, and only the loop can draw on it then.
        if std::mem::take(&mut self.switch_hold.unsaid) {
            let repaint = ClientShellInput {
                repaint: true,
                ..Default::default()
            };
            outcomes.insert(0, repaint);
        }
        outcomes
    }

    fn end_switch(&mut self) {
        self.switch_hold.under_way = None;
        self.switch_hold.refused = None;
        self.switch_hold.dropping = false;
    }

    // ---- the keys

    /// One outcome per event: in an outcome the window sends requests to the server before
    /// keys, so a text and the switch after it must not share one.
    fn replay_held_keys(&mut self) -> Vec<ClientShellInput> {
        let mut events = std::mem::take(&mut self.switch_hold.held);
        self.switch_hold.forget();
        self.switch_hold.replaying = true;
        let mut outcomes = Vec::new();
        while !self.switch_under_way() {
            let Some((_, event)) = events.pop_front() else {
                break;
            };
            outcomes.push(match event {
                RawInputEvent::Key(key) => {
                    let mut outcome = ClientShellInput::default();
                    self.handle_key(key, &mut outcome);
                    self.reconcile_application_scroll_focus(&mut outcome);
                    self.reconcile_input_source();
                    outcome
                }
                event => self.handle_raw_events(vec![event]),
            });
        }
        self.switch_hold.replaying = false;
        // One of them was a switch of its own: the rest waits for that one.
        if !events.is_empty() {
            self.switch_hold.bytes = events.iter().map(|(_, event)| event_bytes(event)).sum();
            self.switch_hold.held = events;
            self.keep_repeat_window(HELD_FOR_AT_MOST);
        }
        outcomes
    }

    /// Whether `key` waits for the switch before anything looks at it. A key that Herdr uses
    /// itself does when it is for the place that the switch leads to, or when something is
    /// held: then it waits behind it.
    pub(super) fn switch_takes_key(&self, key: &TerminalKey) -> bool {
        let hold = &self.switch_hold;
        if hold.under_way.is_none() || matches!(key.code, KeyCode::Modifier(_)) {
            return false;
        }
        let lease_key = InputLeaseKey::new(LOCAL_INPUT_SOURCE, key);
        let still_down =
            key.kind == KeyEventKind::Repeat && self.input_leases.get(&lease_key).is_some();
        if key.kind == KeyEventKind::Release || still_down {
            // Of a key pressed before the switch, or the one that began it: the release ends
            // what that key began, at once, and its repeats are no typing.
            return hold.held.iter().any(|(_, event)| {
                matches!(event, RawInputEvent::Key(press)
                    if press.kind != KeyEventKind::Release && is_release_of(key, press))
            });
        }
        if !hold.held.is_empty() {
            return true;
        }
        if self.overlay.is_some() {
            return false;
        }
        // Copy mode is of the pane that is left, and a popup on its way has no id yet.
        let prefix = self.config.keybinds.matches_prefix(key);
        (self.mode == ClientShellMode::Copy && !prefix)
            || (self.popup_pending && self.popup_terminal_id.is_none())
            || self.is_for_this_place(key)
    }

    /// Whether `key` is a shortcut for the pane, tab or space with the focus. After the prefix
    /// key it waits with the prefix mode still on, which then reads it.
    fn is_for_this_place(&self, key: &TerminalKey) -> bool {
        let keybinds = &self.config.keybinds;
        let binding = match self.mode {
            _ if self.overlay.is_some() || self.popup_input_target().is_some() => None,
            ClientShellMode::Terminal if self.is_repeat_move(key) => return true,
            ClientShellMode::Terminal => {
                crate::input::resolve_direct_binding(&keybinds.keybinds, key)
            }
            // Twice the prefix key is for the pane.
            ClientShellMode::Prefix if keybinds.matches_prefix(key) => return true,
            ClientShellMode::Prefix => {
                crate::input::resolve_prefix_binding(&keybinds.keybinds, key)
            }
            _ => None,
        };
        match binding {
            Some(KeybindMatch::Action(action)) => acts_on_this_place(action),
            Some(KeybindMatch::Command(_)) => true,
            None => false,
        }
    }

    /// A shortcut that is held down goes on at the speed of the switches: what it repeats
    /// during one is no wish of its own, and would run on after the key is up.
    pub(super) fn switch_skips_repeat(&self, key: &TerminalKey) -> bool {
        key.kind == KeyEventKind::Repeat && self.switch_under_way() && self.is_for_this_place(key)
    }

    pub(super) fn switch_takes_text(&self) -> bool {
        let hold = &self.switch_hold;
        hold.under_way.is_some()
            && (!hold.held.is_empty()
                || (self.overlay.is_none()
                    && !self.popup_keys_are_ours()
                    && (self.popup_pending
                        || matches!(self.mode, ClientShellMode::Terminal | ClientShellMode::Copy))))
    }

    /// A key that was down before the switch goes on repeating: the pane that is left gets
    /// no more of it.
    pub(super) fn switch_ends_repeat(&self, lease_key: &InputLeaseKey<u8>) -> bool {
        self.switch_under_way()
            && matches!(
                self.input_leases.get(lease_key),
                Some(InputLease::Forwarded(_))
            )
    }

    pub(super) fn hold_for_switch(&mut self, event: RawInputEvent, outcome: &mut ClientShellInput) {
        let hold = &mut self.switch_hold;
        let bytes = event_bytes(&event);
        let fits = hold.held.len() < MAX_HELD_EVENTS && hold.bytes + bytes <= MAX_HELD_BYTES;
        if fits && !hold.dropping {
            hold.bytes += bytes;
            hold.held.push_back((Instant::now(), event));
            self.keep_repeat_window(HELD_FOR_AT_MOST);
            return;
        }
        let reason = if fits {
            "The switch before them is not done yet."
        } else {
            "It was too much to keep."
        };
        hold.held.push_back((Instant::now(), event));
        outcome.repaint |= self.drop_held_keys(reason);
    }

    /// Drops everything that is held, and says so each time. Returns whether there was any.
    fn drop_held_keys(&mut self, reason: &str) -> bool {
        let dropped = self.switch_hold.forget();
        if dropped == 0 {
            return false;
        }
        self.switch_hold.dropping = true;
        self.switch_hold.unsaid = true;
        self.repeat_until = None;
        if self.mode == ClientShellMode::Prefix {
            // The key after the prefix key is gone: the next one is no second half of it.
            self.mode = self.mode_after_prefix();
            self.reconcile_input_source();
        }
        tracing::warn!(dropped, reason, "input typed during a switch was dropped");
        let shown = self.push_endpoint_notice(
            ClientEndpointNoticeKind::Rejected,
            "switch-keys-dropped",
            "Keys not sent",
            reason,
        );
        if !shown {
            // The same words are still on screen: they stay longer.
            if let Some(notice) = self.visible_endpoint_notice.as_mut() {
                notice.deadline = Instant::now() + Duration::from_secs(3);
            }
        }
        true
    }
}

/// Whether `action` works on the pane, tab or space with the focus, or counts from it. The
/// others work at once during a switch: a jump to a fixed place takes the place of the switch.
/// There is no default on purpose, so that a new action gets its answer here.
fn acts_on_this_place(action: KeybindAction) -> bool {
    use KeybindAction::*;
    match action {
        NewWorkspace | NewWorktree | OpenWorktree | RemoveWorktree | RenameWorkspace
        | TogglePinWorkspace | WorkspaceAppearance | CloseWorkspace | TogglePinAgent
        | PreviousWorkspace | NextWorkspace | PreviousAgent | NextAgent => true,
        NewTab | RenameTab | SwitchTab(_) | PreviousTab | NextTab | MoveTabPrevious
        | MoveTabNext | CloseTab => true,
        RenamePane | BreakPane | MovePaneToTab | MovePaneNextTab | MovePanePrevTab
        | FocusPaneLeft | FocusPaneDown | FocusPaneUp | FocusPaneRight | SwapPaneLeft
        | SwapPaneDown | SwapPaneUp | SwapPaneRight | SplitVertical | SplitHorizontal
        | ClosePane | RespawnPane | OpenPaneTodos | AddPaneTodo | EditScrollback | ClearPane
        | ClearScrollback | BalancePanes | NextLayout | ToggleSyncPanes | RedrawPanes
        | TogglePaneSync | Zoom | EnterResizeMode | ResizePaneLeft | ResizePaneDown
        | ResizePaneUp | ResizePaneRight | CyclePaneNext | CyclePanePrevious | LastPane
        | DisplayPanes | InfoMode => true,
        CopyMode | CopyModePageUp | CopyModeHalfPageUp | CopyModeLineUp | CopyModePageDown
        | CopyModeHalfPageDown | CopyModeLineDown | ScrollToLastAnswer | ScrollToBottom => true,
        SwitchWorkspace(_) | FocusAgent(_) | SwitchSuperspace(_) | SwitchSuperspaceAll
        | PreviousSuperspace | NextSuperspace | PeekWorkspaceZero => false,
        SuperspacePicker
        | AddMachine
        | AddSuperspace
        | WorkspacePicker
        | OpenTodoBoard
        | OpenWorkPanel
        | CommandPalette
        | SidebarSearch
        | OpenNavigator
        | Help
        | Settings
        | OpenNotificationTarget
        | OpenNotificationCenter => false,
        MarkAllRead | ToggleIdleAgents | ToggleSidebar | ReloadConfig | Detach => false,
    }
}

fn event_bytes(event: &RawInputEvent) -> usize {
    match event {
        RawInputEvent::Paste(text) => text.len(),
        RawInputEvent::Text(text) => text.as_str().len(),
        _ => 1,
    }
}
