//! Keys typed right after a click on another machine go to what was clicked there, or nowhere
//! (fork issue 666). Both machines have panes with the same ids.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::switch_hold::{Window, PLACES};
use super::*;
use crate::api::schema::{Method, WorkspaceTarget};
use crate::client::endpoint::{
    EndpointActivationIntent, EndpointNegotiation, EndpointRegistry, EndpointTransport,
    PendingEndpointActivation, ProfileId, SavedSshEndpoint,
};
use crate::client::{
    endpoint_commands::EndpointCommands, shell_runtime, ClientLoopEvent, ClientState,
};

use ClientEndpointFocusTarget::{Pane, Tab, Workspace};
use MachineChange::{Offline, UnderWay};

const NOW: Duration = Duration::ZERO;

fn far() -> ClientEndpointId {
    ClientEndpointId::Ssh(ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap())
}

/// The window of `switch_hold`, with a second machine in the list.
fn two_machines() -> Window {
    let mut window = Window::new();
    let ClientEndpointId::Ssh(id) = far() else {
        unreachable!()
    };
    window.state.set_endpoint_catalog(&[SavedSshEndpoint {
        id,
        label: "Studio".into(),
        target: "dev@studio.example".into(),
        session: "main".into(),
        enabled: true,
    }]);
    let mut there = window.state.snapshot.as_deref().unwrap().clone();
    there.boot_id = "boot-far".into();
    let terminals = PLACES.map(|(pane, ..)| (pane.to_owned(), format!("terminal-{pane}")));
    there
        .resource_facts
        .get_or_insert_with(Default::default)
        .pane_terminals = Some(terminals.into());
    let state = &mut window.state;
    state.set_endpoint_status(&far(), ClientEndpointStatus::Online);
    state.set_endpoint_snapshot(&far(), Box::new(there));
    assert!(state.active_endpoint_id.is_local());
    window
}

fn pane(id: &str) -> ClientEndpointFocusTarget {
    Pane(id.into())
}

/// A click that the window's loop has to follow. What it hands to the loop.
fn clicks_on(
    window: &mut Window,
    machine: ClientEndpointId,
    target: Option<ClientEndpointFocusTarget>,
) -> Option<ClientShellAction> {
    let mut outcome = ClientShellInput::default();
    match target {
        Some(target) => window
            .state
            .focus_or_activate(machine, target, &mut outcome),
        None => window.state.activate_endpoint(machine, &mut outcome),
    };
    assert!(outcome.requests.is_empty());
    outcome.actions.pop()
}

/// The machine and its pane are on screen; the loop does not take input for it yet.
fn shows(window: &mut Window, machine: &ClientEndpointId, pane: &str) {
    assert!(window.state.activate_endpoint_projection(machine));
    window.data_shows(pane);
    let boot = window.state.snapshot.as_deref().unwrap().boot_id.clone();
    let mut picture = surface();
    picture.boot_id = boot;
    window.picture_with(picture);
    assert_eq!(
        window.settles_while(UnderWay, NOW),
        "",
        "not before its input"
    );
}

#[test]
fn text_and_enter_go_to_what_was_clicked_there_and_back_here() {
    for (target, goal) in [
        (Some(Workspace("w2".into())), "d"),
        (Some(Tab("t2".into())), "c"),
        (Some(pane("b")), "b"),
        (None, "a"),
    ] {
        let mut window = two_machines();
        clicks_on(&mut window, far(), target).expect("the loop goes there");
        assert_eq!(window.types("make\r"), "");
        assert_eq!(window.settles_while(UnderWay, NOW), "");
        shows(&mut window, &far(), goal);
        assert_eq!(window.types("x"), "", "still on the way");
        assert_eq!(window.settles(), format!("far/{goal}:make⏎x"));
        assert_eq!(window.types("y"), format!("far/{goal}:y"));

        clicks_on(&mut window, ClientEndpointId::Local, Some(pane("c"))).expect("and back");
        assert_eq!(window.types("ls\r"), "");
        shows(&mut window, &ClientEndpointId::Local, "c");
        assert_eq!(window.settles(), "c:ls⏎");
        assert_eq!(window.notice(), None);
    }
}

/// The commands of the two machines are not the same, so the keys change on the way (fork
/// issue 727).
#[test]
fn a_shortcut_waits_for_a_machine_with_other_commands() {
    for after_the_prefix_key in [true, false] {
        let mut window = two_machines();
        let endpoint = window.state.endpoints.iter_mut();
        let mut there = endpoint
            .filter(|endpoint| endpoint.endpoint_id == far())
            .find_map(|endpoint| endpoint.snapshot.as_deref().cloned())
            .unwrap();
        there.commands.clear();
        window.state.set_endpoint_snapshot(&far(), Box::new(there));

        clicks_on(&mut window, far(), Some(pane("b"))).expect("the loop goes there");
        window.prefix();
        if !after_the_prefix_key {
            window.press(KeyCode::Char('v'));
        }
        shows(&mut window, &far(), "b");
        if after_the_prefix_key {
            window.press(KeyCode::Char('v'));
        }
        assert!(window.asked.is_empty());
        assert_eq!(window.settles(), "", "no letter for the shell there");
        let split = &window.asked[0].1;
        assert!(
            matches!(split, Method::PaneSplit(at) if at.target_pane_id.as_deref() == Some("b")),
            "{split:?}"
        );
        assert_eq!(window.notice(), None);
    }
}

#[test]
fn a_machine_that_is_not_reached_gets_nothing_and_neither_does_this_one() {
    let mut window = two_machines();
    for _ in 0..2 {
        clicks_on(&mut window, far(), Some(pane("b")));
        assert_eq!(window.types("rm\r"), "");
        assert_eq!(window.settles_while(UnderWay, NOW), "");
        assert_eq!(window.settles(), "", "the loop gave up");
        let notice = window.notice().expect("a notice");
        assert!(notice.ends_with("could not be reached."), "{notice}");
        assert!(!window.state.switch_under_way());
    }
    assert_eq!(window.types("x"), "a:x");
}

#[test]
fn a_machine_that_is_lost_at_the_last_moment_gets_nothing() {
    let mut window = two_machines();
    clicks_on(&mut window, far(), Some(pane("b")));
    assert_eq!(window.types("rm\r"), "");
    shows(&mut window, &far(), "b");
    assert_eq!(window.settles_while(Offline, NOW), "");
    window.says_keys_not_sent();
}

#[test]
fn text_in_one_write_with_a_click_on_a_machine_that_is_away_is_for_nobody() {
    let mut window = two_machines();
    let away = ClientEndpointStatus::Reconnecting;
    window.state.set_endpoint_status(&far(), away);
    for target in [Some(pane("b")), None] {
        assert!(clicks_on(&mut window, far(), target).is_none());
        assert_eq!(window.types("rm\r"), "");
        assert_eq!(window.settles(), "");
        window.says_keys_not_sent();
    }
    assert_eq!(window.types("x"), "a:x");
}

#[test]
fn another_click_drops_what_was_typed_for_the_first() {
    let places = [(far(), "d"), (ClientEndpointId::Local, "b")];
    for (machine, goal) in places {
        let mut window = two_machines();
        clicks_on(&mut window, far(), Some(pane("b")));
        assert_eq!(window.types("old"), "");
        clicks_on(&mut window, machine.clone(), Some(pane(goal)));
        window.says_keys_not_sent();
        assert_eq!(window.types("new"), "");
        shows(&mut window, &machine, goal);
        let sent = window.settles();
        assert_eq!(sent.trim_start_matches("far/"), format!("{goal}:new"));
        assert_eq!(sent.starts_with("far/"), !machine.is_local());
    }
}

#[test]
fn a_click_there_and_back_to_the_pane_on_screen_keeps_the_last_text() {
    let mut window = two_machines();
    clicks_on(&mut window, far(), Some(pane("b")));
    clicks_on(&mut window, ClientEndpointId::Local, Some(pane("a")));
    assert_eq!(window.types("x\r"), "");
    assert_eq!(window.settles_while(UnderWay, NOW), "");
    assert_eq!(window.settles(), "a:x⏎");
    assert_eq!(window.notice(), None);
}

/// The loop makes the last switch it is asked for. Were the way back only a request to the
/// machine on screen, the window would still leave it.
#[test]
fn back_to_the_other_machine_before_it_is_left_is_for_the_loop_too() {
    let here = ClientEndpointId::Local;
    let back = |window: &mut Window, target: Option<&str>| {
        let action = clicks_on(window, far(), target.map(pane));
        let Some(ClientShellAction::ActivateEndpoint {
            endpoint_id,
            target: to,
        }) = action
        else {
            panic!("the loop has to know");
        };
        assert_eq!((endpoint_id, to), (far(), target.map(pane)));
    };
    for first in [Some("d"), None] {
        let mut window = two_machines();
        clicks_on(&mut window, far(), Some(pane("b")));
        shows(&mut window, &far(), "b");
        window.settles();

        clicks_on(&mut window, here.clone(), Some(pane("a"))).expect("the loop goes there");
        back(&mut window, first);
        // On its way back it can still be sent to another place there.
        back(&mut window, Some("b"));
        assert_eq!(window.types("x"), "");
        assert_eq!(window.settles_while(UnderWay, NOW), "");
        assert_eq!(window.settles(), "far/b:x");
        assert_eq!(window.notice(), None);

        let after = clicks_on(&mut window, far(), Some(pane("d")));
        let asks = matches!(after, Some(ClientShellAction::Endpoint { .. }));
        assert!(asks, "no change runs: the machine is asked");
    }
}

#[test]
fn the_address_is_of_the_picture_that_shows_what_was_clicked() {
    let mut window = two_machines();
    clicks_on(&mut window, far(), Some(pane("b")));
    assert_eq!(window.types("x"), "");
    shows(&mut window, &far(), "a");
    shows(&mut window, &far(), "b");
    assert_eq!(window.settles(), "far/b:x");

    let mut window = two_machines();
    clicks_on(&mut window, far(), None);
    assert_eq!(window.types("x"), "");
    assert!(window.state.activate_endpoint_projection(&far()));
    window.data_shows("b");
    assert_eq!(window.settles_while(UnderWay, NOW), "", "no picture yet");
    shows(&mut window, &far(), "a");
    assert_eq!(window.settles(), "far/a:x");
}

#[test]
fn a_switch_on_a_machine_that_is_cut_off_says_so() {
    let mut window = two_machines();
    window.clicks("b");
    assert_eq!(window.types("rm\r"), "");
    window.says_yes();
    window.data_shows("b");
    window.picture();
    assert_eq!(window.settles_while(Offline, NOW), "");
    window.says_keys_not_sent();
}

#[test]
fn the_same_pane_id_on_the_two_machines_is_two_places() {
    let mut window = two_machines();
    clicks_on(&mut window, far(), Some(pane("a")));
    assert_eq!(window.types("x"), "", "`a` of this machine is on screen");
    clicks_on(&mut window, ClientEndpointId::Local, Some(pane("a")));
    window.says_keys_not_sent();
}

#[test]
fn text_is_for_the_program_that_the_first_picture_showed() {
    type Change = fn(&mut Window);
    let changes: [(&str, Change); 3] = [
        ("another pane of the space", |window| window.data_shows("b")),
        ("another terminal", |window| {
            let mut data = window.state.snapshot.as_deref().unwrap().clone();
            data.revision += 1;
            let facts = data.resource_facts.as_mut().unwrap();
            let terminals = facts.pane_terminals.as_mut().unwrap();
            terminals.insert("a".into(), "terminal-new".into());
            window.state.set_snapshot(Box::new(data));
        }),
        ("another start of the server", |window| {
            let mut data = window.state.snapshot.as_deref().unwrap().clone();
            data.boot_id = "boot-new".into();
            window.state.set_snapshot(Box::new(data));
        }),
    ];
    for (name, change) in changes {
        let mut window = two_machines();
        clicks_on(&mut window, far(), Some(Workspace("w1".into())));
        assert_eq!(window.types("rm\r"), "");
        shows(&mut window, &far(), "a");
        change(&mut window);
        assert_eq!(window.settles(), "", "{name}");
        window.says_keys_not_sent();
    }
}

#[test]
fn a_machine_that_takes_too_long_gets_no_part_of_the_text() {
    let mut window = two_machines();
    clicks_on(&mut window, far(), Some(pane("b")));
    assert_eq!(window.types("git comm"), "");
    let (early, late) = (Duration::from_secs(1), Duration::from_millis(2100));
    assert_eq!(window.settles_while(UnderWay, early), "");
    assert_eq!(window.notice(), None);
    assert_eq!(window.settles_while(UnderWay, late), "");
    window.says_keys_not_sent();
    assert_eq!(window.types("it\r"), "");
    window.says_keys_not_sent();
    shows(&mut window, &far(), "b");
    assert_eq!(window.settles(), "");
    assert_eq!(window.types("x"), "far/b:x");
}

#[test]
fn a_paste_waits_for_the_machine_too() {
    let mut window = two_machines();
    clicks_on(&mut window, far(), Some(pane("b")));
    assert_eq!(window.types("\x1b[200~two words\x1b[201~"), "");
    shows(&mut window, &far(), "b");
    assert_eq!(window.settles(), "far/b:[two words]");
}

/// The picture of the machine is there before its input: a click on it is a request then.
#[test]
fn a_click_on_the_machine_before_it_takes_input_waits_for_both() {
    let mut window = two_machines();
    clicks_on(&mut window, far(), Some(pane("a")));
    shows(&mut window, &far(), "a");
    window.asks(Method::WorkspaceFocus(WorkspaceTarget {
        workspace_id: "w2".into(),
    }));
    assert_eq!(window.types("x"), "");
    let (id, _) = window.asked.remove(0);
    let yes = Ok(crate::api::schema::ResponseResult::Ok {});
    window.state.handle_endpoint_result("boot-far", &id, yes);
    shows(&mut window, &far(), "d");
    assert_eq!(window.settles(), "far/d:x");
}

// ---- with the window's loop

type Sent = Arc<Mutex<Vec<ClientMessage>>>;

struct Link(Sent);

impl EndpointTransport for Link {
    fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
        self.0.lock().unwrap().push(message.clone());
        Ok(())
    }
}

/// The loop's own values, with both machines connected and this one on screen.
struct Loop {
    state: ClientState,
    links: EndpointRegistry,
    scheduled: Option<ClientLoopEvent>,
    pending: Option<PendingEndpointActivation>,
    sent: Sent,
}

impl Loop {
    fn new(window: Window) -> Self {
        let sent = Sent::default();
        let can = || {
            use crate::protocol::endpoint::{
                PRESENTATION_EFFECTS_FENCE_CAPABILITY, SURFACE_INTEREST_CAPABILITY,
            };
            let both = [
                SURFACE_INTEREST_CAPABILITY,
                PRESENTATION_EFFECTS_FENCE_CAPABILITY,
            ];
            EndpointNegotiation::new(
                vec!["client_shell.surface.set".into()],
                both.map(str::to_owned).into(),
            )
        };
        let mut links = EndpointRegistry::new(Link(sent.clone()), 1, can());
        links.insert(far(), Link(sent.clone()), 7, can(), false);
        let mut state = ClientState::test_new();
        state.shell = Some(window.state);
        Self {
            state,
            links,
            scheduled: None,
            pending: None,
            sent,
        }
    }

    /// One turn. How many keys went out in it.
    fn turns(&mut self) -> usize {
        self.sent.lock().unwrap().clear();
        let ends = shell_runtime::settle_switch(
            &mut self.state,
            &mut self.links,
            &mut self.pending,
            &mut EndpointCommands::default(),
            &mut crate::platform::RealPrefixInputSource::default(),
            &mut self.scheduled,
            Instant::now(),
        );
        assert!(!ends.unwrap());
        let sent = self.sent.lock().unwrap();
        let keys = |message: &&ClientMessage| matches!(message, ClientMessage::ClientShellPaneInput { pane_id, .. } if pane_id == "b");
        sent.iter().filter(keys).count()
    }

    fn is_waiting(&self) -> bool {
        self.state.shell.as_ref().unwrap().switch_under_way()
    }
}

fn typed_for_far_b(picture: bool) -> Loop {
    let mut window = two_machines();
    clicks_on(&mut window, far(), Some(pane("b")));
    assert_eq!(window.types("x\r"), "");
    if picture {
        shows(&mut window, &far(), "b");
    }
    Loop::new(window)
}

fn intent(endpoint_id: ClientEndpointId) -> Option<EndpointActivationIntent> {
    Some(EndpointActivationIntent {
        endpoint_id,
        target: None,
    })
}

#[test]
fn the_loop_sends_the_text_once_the_machine_takes_input() {
    let mut turn = typed_for_far_b(true);
    turn.scheduled = Some(ClientLoopEvent::ActivateEndpoint {
        endpoint_id: far(),
        target: None,
        force: false,
    });
    assert_eq!(turn.turns(), 0);
    assert!(turn.is_waiting());

    turn.scheduled = None;
    assert!(turn.links.set_surface_active(&far(), true));
    assert!(turn.links.set_active(&far()));
    assert_eq!(turn.turns(), 2);
    assert!(!turn.is_waiting());
}

#[test]
fn the_loop_sends_nothing_to_a_machine_without_input() {
    let mut turn = typed_for_far_b(true);
    assert!(turn.links.set_surface_active(&far(), true));
    assert!(turn.links.set_active(&far()));
    assert!(turn.links.set_surface_active(&far(), false));
    assert_eq!(turn.turns(), 0);
    assert!(!turn.is_waiting());
}

#[test]
fn the_text_waits_for_the_link_of_a_machine_that_sleeps() {
    let mut turn = typed_for_far_b(false);
    turn.state.quiet_links.hold_activation(intent(far()));
    assert_eq!(turn.turns(), 0);
    assert!(turn.is_waiting());
    // The link does not come back.
    turn.state.quiet_links.drop_activation(&far());
    assert_eq!(turn.turns(), 0);
    assert!(!turn.is_waiting());
}

#[test]
fn the_text_waits_for_this_machine_to_be_back() {
    let mut turn = typed_for_far_b(false);
    turn.state.deferred_local_activation = intent(ClientEndpointId::Local);
    assert_eq!(turn.turns(), 0);
    assert!(turn.is_waiting());
}

/// A switch on this machine has nothing to do with the one that sleeps.
#[test]
fn a_sleeping_machine_does_not_hold_up_a_switch_here() {
    let mut window = two_machines();
    window.clicks("b");
    assert_eq!(window.types("x"), "");
    window.says_yes();
    window.data_shows("b");
    window.picture();
    let mut turn = Loop::new(window);
    turn.state.quiet_links.hold_activation(intent(far()));
    assert_eq!(turn.turns(), 1);
}

/// The change can take seconds, and no other picture is drawn until it is over.
#[test]
fn keys_not_sent_shows_while_the_screen_is_frozen_for_the_change() {
    let mut window = two_machines();
    clicks_on(&mut window, far(), Some(pane("b")));
    assert_eq!(window.types("old"), "");
    clicks_on(&mut window, far(), Some(pane("c")));
    let mut turn = Loop::new(window);
    let shell = turn.state.shell.as_ref().unwrap();
    let size = shell_runtime::client_shell_resize_message(shell, 100, 30, 8, 16, false);
    let now = Instant::now();
    let begun = PendingEndpointActivation::begin(shell, &mut turn.links, far(), None, size, 1, now);
    let Ok(begun) = begun else {
        panic!("the change does not begin");
    };
    turn.pending = Some(begun);
    turn.state.freeze_presentation();

    // A picture that goes out fulfils this.
    turn.state.request_repaint();
    assert_eq!(turn.turns(), 0);
    assert!(!turn.state.repaint_pending, "the notice is drawn");
    assert!(turn.state.presentation_frozen);
    turn.state.request_repaint();
    assert_eq!(turn.turns(), 0);
    assert!(turn.state.repaint_pending, "once");
}
