//! The last-pane key goes back across machines (fork issue 611).

use std::time::{Duration, Instant};

use super::*;
use crate::client::endpoint::{
    ClientEndpointId, ClientEndpointStatus, ProfileId, SavedSshEndpoint,
};
use crate::client::shell::zero_peek::{PeekWhile, ZeroPeek};

/// A machine with the panes `ids`; the first one is focused.
fn machine(boot: &str, ids: &[&str]) -> ClientShellSnapshot {
    let mut projected = snapshot();
    projected.boot_id = boot.into();
    let template = projected.panes[0].clone();
    projected.panes = ids
        .iter()
        .map(|id| {
            let mut pane = template.clone();
            pane.pane_id = (*id).into();
            pane
        })
        .collect();
    focus(&mut projected, ids[0]);
    projected
}

fn focus(projected: &mut ClientShellSnapshot, id: &str) {
    projected.revision += 1;
    projected.focused_pane_id = Some(id.into());
    for pane in &mut projected.panes {
        pane.focused = pane.pane_id == id;
    }
}

/// This machine shows `a` of `a`, `b`, `c`; the other machine has `a`, `y` with `a` focused.
/// The ids of two machines can be equal.
fn two_machines() -> (ClientShellState, ClientEndpointId) {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let profile = SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "build".into(),
        target: "dev@build.example".into(),
        session: "default".into(),
        enabled: true,
    };
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    state.set_snapshot(Box::new(machine("boot-1", &["a", "b", "c"])));
    state.set_endpoint_snapshot(&remote, Box::new(machine("remote-boot", &["a", "y"])));
    (state, remote)
}

fn shows(state: &mut ClientShellState, id: &str) {
    let mut projected = state.snapshot.as_deref().unwrap().clone();
    focus(&mut projected, id);
    state.set_snapshot(Box::new(projected));
}

/// Where the key goes: the machine and the pane.
fn press(state: &mut ClientShellState) -> Option<(ClientEndpointId, String)> {
    let mut outcome = ClientShellInput::default();
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::LastPane),
        &mut outcome,
    );
    outcome.actions.iter().find_map(|action| match action {
        ClientShellAction::ActivateEndpoint {
            endpoint_id,
            target: Some(ClientEndpointFocusTarget::Pane(id)),
        } => Some((endpoint_id.clone(), id.clone())),
        ClientShellAction::Endpoint {
            endpoint_id,
            request,
            ..
        } => match &request.method {
            crate::api::schema::Method::PaneFocus(target) => {
                Some((endpoint_id.clone(), target.pane_id.clone()))
            }
            _ => None,
        },
        _ => None,
    })
}

#[test]
fn the_key_goes_back_and_forth_between_two_machines() {
    let (mut state, remote) = two_machines();
    let local = ClientEndpointId::Local;
    assert_eq!(press(&mut state), None, "nothing was shown before");

    assert!(state.activate_endpoint_projection(&remote));
    assert_eq!(press(&mut state), Some((local.clone(), "a".into())));
    assert!(state.activate_endpoint_projection(&local));
    assert_eq!(press(&mut state), Some((remote.clone(), "a".into())));

    // Within one machine it stays there.
    shows(&mut state, "b");
    assert_eq!(press(&mut state), Some((local.clone(), "a".into())));

    // A new snapshot of the same pane is no move.
    shows(&mut state, "b");
    assert_eq!(press(&mut state), Some((local, "a".into())));
}

#[test]
fn the_key_skips_a_pane_that_is_gone_or_out_of_reach() {
    let (mut state, remote) = two_machines();
    assert!(state.activate_endpoint_projection(&remote));
    assert!(state.activate_endpoint_projection(&ClientEndpointId::Local));

    state.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
    assert_eq!(press(&mut state), None, "offline");
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    assert_eq!(press(&mut state), Some((remote.clone(), "a".into())));

    state.set_endpoint_snapshot(&remote, Box::new(machine("remote-boot", &["y"])));
    assert_eq!(press(&mut state), None, "the pane is gone");
    state.set_endpoint_snapshot(&remote, Box::new(machine("restarted", &["a"])));
    assert_eq!(press(&mut state), None, "the id is another pane now");
}

#[test]
fn a_peek_at_the_zero_space_is_not_a_move() {
    let (mut state, _) = two_machines();
    shows(&mut state, "b");
    let space = |id: &str| (ClientEndpointId::Local, id.to_owned());
    state.zero_peek = Some(ZeroPeek::Showing {
        from: space("ws_1"),
        zero: space("mon"),
        lasts: PeekWhile::Until(Instant::now() + Duration::from_secs(9)),
    });
    shows(&mut state, "c");
    state.zero_peek = None;
    shows(&mut state, "b");
    assert_eq!(
        press(&mut state),
        Some((ClientEndpointId::Local, "a".into())),
        "still the pane from before the peek"
    );
}
