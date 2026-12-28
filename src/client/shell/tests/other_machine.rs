//! Right clicks on the rows of a machine that is not on screen (fork issue 652).

use std::sync::{Arc, Mutex};

use super::*;
use crate::api::schema::{Method, ResponseResult};
use crate::client::endpoint::{
    EndpointNegotiation, EndpointRegistry, EndpointTransport, ProfileId, SavedSshEndpoint,
};
use crate::protocol::endpoint::{INACTIVE_SURFACE_METHODS, INACTIVE_SURFACE_METHODS_CAPABILITY};

fn names(methods: &[&str]) -> Vec<String> {
    methods.iter().map(|method| (*method).to_owned()).collect()
}

/// A window on this computer that also lists `Build`, whose one space has an agent that is done.
fn window() -> (ClientShellState, ClientEndpointId) {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let profile = SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "dev@build.example".into(),
        session: "agents".into(),
        enabled: true,
    };
    let build = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&build, ClientEndpointStatus::Online);
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    let mut remote = snapshot();
    remote.boot_id = "build-boot".into();
    remote.workspaces[0].label = "far-space".into();
    remote.workspaces[0].branch = Some("main".into());
    remote.agents = vec![ClientShellAgent {
        pane_id: "pane_1".into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_1".into(),
        name: Some("far-agent".into()),
        display_agent: None,
        agent: Some("pi".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: AgentStatus::Working,
        state_change_seq: 1,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: false,
    }];
    remote.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
        workspace_pins: Some(Default::default()),
        pane_pins: Some(Default::default()),
        ..Default::default()
    });
    // This window saw it work and end, so it is done and not seen yet.
    state.set_endpoint_snapshot(&build, Box::new(remote.clone()));
    remote.agents[0].agent_status = AgentStatus::Idle;
    remote.agents[0].state_change_seq = 2;
    state.set_endpoint_snapshot(&build, Box::new(remote));
    state.set_endpoint_methods_for(&build, Some(names(INACTIVE_SURFACE_METHODS)));
    state.set_endpoint_takes_inactive_methods(&build, true);
    (state, build)
}

fn right_click(state: &mut ClientShellState, point: (u16, u16)) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: point.0,
        row: point.1,
        modifiers: KeyModifiers::empty(),
    })])
}

fn right_click_space(state: &mut ClientShellState, machine: &ClientEndpointId) -> ClientShellInput {
    state.compose(120, 40).expect("a frame");
    let mut rows = state.hits.workspaces.iter();
    let hit = rows.find(|hit| &hit.endpoint_id == machine);
    let rect = hit.expect("a space row").rect;
    right_click(state, (rect.x + 2, rect.y))
}

fn right_click_agent(state: &mut ClientShellState, machine: &ClientEndpointId) -> ClientShellInput {
    state.compose(120, 40).expect("a frame");
    let mut rows = state.hits.endpoint_agents.iter();
    let rect = rows
        .find(|(_, endpoint_id, _)| endpoint_id == machine)
        .expect("an agent row")
        .0;
    right_click(state, (rect.x + 2, rect.y))
}

fn menu_labels(state: &ClientShellState) -> Vec<String> {
    match state.overlay.as_ref() {
        Some(ClientShellOverlay::ContextMenu(menu)) => {
            let items = menu.items().into_iter();
            items.map(|item| item.label.into_owned()).collect()
        }
        _ => Vec::new(),
    }
}

fn pick(state: &mut ClientShellState, label: &str) -> ClientShellInput {
    let labels = menu_labels(state);
    let index = labels.iter().position(|item| item == label);
    let index = index.unwrap_or_else(|| panic!("no {label} in {labels:?}"));
    let mut outcome = ClientShellInput::default();
    state.activate_context_menu_item(index, &mut outcome);
    outcome
}

/// The one request of `outcome`: its machine, the boot it aims at, its id and what it asks.
fn request(outcome: ClientShellInput) -> (ClientEndpointId, String, String, Method) {
    let mut actions = outcome.actions.into_iter();
    let Some(ClientShellAction::Endpoint {
        endpoint_id,
        boot_id,
        request,
        ..
    }) = actions.next()
    else {
        panic!("no request");
    };
    assert!(actions.next().is_none(), "one request, and no focus change");
    (endpoint_id, boot_id, request.id, request.method)
}

fn notice(state: &ClientShellState) -> &str {
    let notice = state.visible_endpoint_notice.as_ref();
    &notice.expect("a notice").body
}

#[test]
fn the_rows_of_another_machine_have_a_menu_without_what_needs_the_window_there() {
    let (mut state, build) = window();
    assert!(right_click_space(&mut state, &build).actions.is_empty());
    assert_eq!(
        menu_labels(&state),
        [
            "Pin",
            "Rename",
            "Icon & colour...",
            "Close",
            "Mark space read",
            "Mark all read"
        ],
        "a git space, and no worktree entry"
    );
    state.overlay = None;
    assert!(right_click_agent(&mut state, &build).actions.is_empty());
    assert_eq!(menu_labels(&state), ["Pin", "Rename pane", "Mark all read"]);
    assert!(state.endpoint_is_active(&ClientEndpointId::Local));
}

#[test]
fn an_entry_goes_to_the_machine_of_its_row_and_moves_nothing() {
    let (mut state, build) = window();
    right_click_space(&mut state, &build);
    let (machine, boot, _, method) = request(pick(&mut state, "Pin"));
    assert_eq!((&machine, boot.as_str()), (&build, "build-boot"));
    assert!(matches!(method, Method::WorkspacePin(target) if target.workspace_id == "ws_1"));

    right_click_agent(&mut state, &build);
    let (machine, _, _, method) = request(pick(&mut state, "Pin"));
    assert_eq!(machine, build);
    assert!(matches!(method, Method::AgentPin(target) if target.target == "pane_1"));

    right_click_space(&mut state, &build);
    let (machine, _, _, method) = request(pick(&mut state, "Mark space read"));
    assert_eq!(machine, build);
    assert!(
        matches!(method, Method::PaneMarkSeen(params) if params.workspace_id.as_deref() == Some("ws_1"))
    );
    right_click_space(&mut state, &build);
    assert!(
        !menu_labels(&state).contains(&"Mark space read".to_owned()),
        "read in this window at once"
    );
    assert!(state.endpoint_is_active(&ClientEndpointId::Local));
}

#[test]
fn a_new_name_goes_to_the_machine_of_the_row() {
    let (mut state, build) = window();
    right_click_space(&mut state, &build);
    assert!(pick(&mut state, "Rename").actions.is_empty());
    let Some(ClientShellOverlay::Rename(rename)) = state.overlay.as_mut() else {
        panic!("a rename dialog");
    };
    assert_eq!(rename.input.as_str(), "far-space");
    rename.input = "newer".into();
    let mut outcome = ClientShellInput::default();
    state.save_rename_overlay(&mut outcome);
    let (machine, _, _, method) = request(outcome);
    assert_eq!(machine, build);
    assert!(matches!(
        method,
        Method::WorkspaceRename(params) if params.workspace_id == "ws_1" && params.label == "newer"
    ));
}

#[test]
fn a_close_asks_with_the_name_of_the_machine_and_closes_there() {
    let (mut state, build) = window();
    state.config.confirm_close = true;
    right_click_space(&mut state, &build);
    assert!(pick(&mut state, "Close").actions.is_empty());
    let Some(ClientShellOverlay::ConfirmClose(confirm)) = state.overlay.as_ref() else {
        panic!("a confirmation");
    };
    assert!(
        confirm.detail.starts_with("Build: far-space"),
        "{}",
        confirm.detail
    );
    let mut outcome = ClientShellInput::default();
    state.accept_close_confirmation(&mut outcome);
    let (machine, boot, id, method) = request(outcome);
    assert_eq!(machine, build);
    assert!(matches!(method, Method::WorkspaceClose(params) if !params.force));

    // Refused for its open todos: closed at once, as on the machine on screen.
    let refused = |code: &str, message: &str| {
        Err(ClientShellEndpointError {
            code: Some(code.into()),
            message: message.into(),
        })
    };
    assert!(state.request_is_elsewhere(&id));
    let (_, actions) = state.handle_endpoint_result(
        &boot,
        &id,
        refused("confirmation_required", "it has 2 open todos (write, test)"),
    );
    let (machine, boot, id, method) = request(ClientShellInput {
        actions,
        ..Default::default()
    });
    assert_eq!(machine, build);
    assert!(matches!(method, Method::WorkspaceClose(params) if params.force));

    // Any other refusal is told with the name of the machine.
    let (repaint, actions) =
        state.handle_endpoint_result(&boot, &id, refused("not_found", "no such workspace"));
    assert!(repaint && actions.is_empty());
    assert_eq!(notice(&state), "Build: no such workspace.");
}

#[test]
fn an_answer_counts_also_after_the_window_moved_to_a_third_place() {
    let (mut state, build) = window();
    right_click_space(&mut state, &build);
    let (_, boot, id, _) = request(pick(&mut state, "Pin"));
    state.reset_endpoint_projection();
    assert!(state.request_is_elsewhere(&id));
    let (repaint, actions) = state.handle_endpoint_result(&boot, &id, Ok(ResponseResult::Ok {}));
    assert!(!repaint && actions.is_empty());
    assert!(!state.request_is_elsewhere(&id));
}

#[test]
fn a_machine_without_the_method_does_not_offer_it() {
    let (mut state, build) = window();
    state.set_endpoint_methods_for(&build, Some(names(&["workspace.rename"])));
    right_click_space(&mut state, &build);
    assert_eq!(menu_labels(&state), ["Rename"]);
}

#[test]
fn a_machine_that_is_away_or_too_old_gives_a_notice_instead_of_a_menu() {
    let (mut state, build) = window();
    state.set_endpoint_takes_inactive_methods(&build, false);
    right_click_space(&mut state, &build);
    assert!(state.overlay.is_none());
    assert!(notice(&state).starts_with("Build: its Herdr takes no action from here"));

    state.set_endpoint_takes_inactive_methods(&build, true);
    // It goes away while its menu is open.
    right_click_space(&mut state, &build);
    state.set_endpoint_status(&build, ClientEndpointStatus::Reconnecting);
    assert!(pick(&mut state, "Pin").actions.is_empty());
    assert_eq!(
        notice(&state),
        "Build: the machine is away; nothing was done."
    );
    right_click(&mut state, (0, 0));
    state.overlay = None;
    state.open_workspace_context_menu(build, "ws_1".into(), 3, 3);
    assert!(state.overlay.is_none());
    assert_eq!(notice(&state), "Build: the machine is away.");
}

#[derive(Clone, Default)]
struct Link(Arc<Mutex<Vec<ClientMessage>>>);

impl EndpointTransport for Link {
    fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
        self.0.lock().unwrap().push(message.clone());
        Ok(())
    }
}

/// What reaches this computer's server and Build's when `Pin` is chosen on Build's space.
fn pinned_over_the_wire(capabilities: &[&str]) -> (usize, Vec<String>) {
    let (mut state, build) = window();
    let (here, there) = (Link::default(), Link::default());
    let negotiation = |capabilities| EndpointNegotiation::new(Vec::new(), names(capabilities));
    let mut endpoints = EndpointRegistry::new(here.clone(), 1, negotiation(&[]));
    endpoints.insert(
        build.clone(),
        there.clone(),
        4,
        negotiation(capabilities),
        false,
    );
    right_click_space(&mut state, &build);
    let actions = pick(&mut state, "Pin").actions;
    crate::client::shell_runtime::dispatch_client_shell_actions(
        actions,
        &mut Default::default(),
        &mut endpoints,
        Some(&mut state),
        &mut Vec::new(),
        &mut None,
    )
    .unwrap();
    assert_eq!(endpoints.active_id(), &ClientEndpointId::Local);
    let there = there.0.lock().unwrap();
    let requests = there.iter().map(|message| match message {
        ClientMessage::ClientShellEndpointRequest { boot_id, request } => {
            format!("{boot_id} {request}")
        }
        other => panic!("{other:?}"),
    });
    let sent_here = here.0.lock().unwrap().len();
    (sent_here, requests.collect())
}

#[test]
fn an_action_is_sent_to_a_machine_that_shows_nothing_here() {
    let (here, there) = pinned_over_the_wire(&[INACTIVE_SURFACE_METHODS_CAPABILITY]);
    assert_eq!(here, 0);
    assert_eq!(there.len(), 1);
    assert!(there[0].starts_with("build-boot "), "{there:?}");
    assert!(there[0].contains("workspace.pin"), "{there:?}");
}

#[test]
fn nothing_is_sent_to_a_server_that_would_refuse_it() {
    assert_eq!(pinned_over_the_wire(&[]), (0, Vec::new()));
}
