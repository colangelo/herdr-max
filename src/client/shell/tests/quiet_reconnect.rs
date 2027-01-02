//! A remote link that closes while the client is dormant (fork issue 337):
//! the client loop's own steps, driven with injected time.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};

use super::{snapshot, surface};
use crate::client::endpoint::{
    ClientEndpointId, ClientEndpointStatus, EndpointNegotiation, EndpointRegistry,
    EndpointSendOutcome, EndpointSupervisors, EndpointTransport, InputClock,
    PendingEndpointActivation, ProfileId, SavedSshEndpoint, REMOTE_DORMANT_AFTER,
};
use crate::client::endpoint_commands::EndpointCommands;
use crate::client::events::ClientLoopEvent;
use crate::client::quiet_reconnect::{
    handle_endpoint_status, handle_transport_failures, hold_activation_for_quiet_link,
    settle_quiet_links, tick_remote_dormancy, wake_remotes, DormantLinkPolicy,
};
use crate::client::shell::ghosts::{Presence, HOLD};
use crate::client::shell::ClientEndpointFocusTarget;
use crate::client::shell_runtime::{finish_client_shell_input, selected_endpoint_activation};
use crate::client::state::ClientState;
use crate::client::ClientError;
use crate::core_machine::presence::ClientPresence;
use crate::platform::REMOTE_BRIDGE_IDLE_TIMEOUT;
use crate::protocol::{ClientKeyCode, ClientMessage, ClientPaneInputEvent};
use crate::raw_input::RawInputEvent;

type Clock = Arc<Mutex<Instant>>;

/// A saved machine's far `remote-client-bridge --idle-timeout-v1`: it exits
/// once no byte went either way for its idle deadline, as the real one does.
#[derive(Clone)]
struct FarBridge {
    clock: Clock,
    last_bytes: Arc<Mutex<Instant>>,
    closed: Arc<AtomicBool>,
    received: Arc<Mutex<Vec<ClientMessage>>>,
    pong_due: Arc<AtomicBool>,
    /// Writes the link still takes before it breaks, for the flush tests.
    sends_left: Arc<AtomicUsize>,
}

impl FarBridge {
    fn new(clock: &Clock) -> Self {
        let now = *clock.lock().unwrap();
        Self {
            clock: clock.clone(),
            last_bytes: Arc::new(Mutex::new(now)),
            closed: Arc::new(AtomicBool::new(false)),
            received: Arc::new(Mutex::new(Vec::new())),
            pong_due: Arc::new(AtomicBool::new(false)),
            sends_left: Arc::new(AtomicUsize::new(usize::MAX)),
        }
    }

    /// The far server answers a health ping.
    fn take_pong(&self) -> bool {
        self.pong_due.swap(false, Ordering::AcqRel)
    }

    /// The bridge's own reaper. Returns whether it has exited.
    fn reap(&self) -> bool {
        let now = *self.clock.lock().unwrap();
        let last = *self.last_bytes.lock().unwrap();
        if now.saturating_duration_since(last) >= REMOTE_BRIDGE_IDLE_TIMEOUT {
            self.closed.store(true, Ordering::Release);
        }
        self.closed.load(Ordering::Acquire)
    }

    fn received(&self) -> Vec<ClientMessage> {
        self.received.lock().unwrap().clone()
    }
}

impl EndpointTransport for FarBridge {
    fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "bridge exited"));
        }
        let left = self.sends_left.load(Ordering::Acquire);
        if left == 0 {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "link broke"));
        }
        if left != usize::MAX {
            self.sends_left.store(left - 1, Ordering::Release);
        }
        *self.last_bytes.lock().unwrap() = *self.clock.lock().unwrap();
        if pings(std::slice::from_ref(message)) > 0 {
            self.pong_due.store(true, Ordering::Release);
        }
        self.received.lock().unwrap().push(message.clone());
        Ok(())
    }
}

/// This Mac's own server: always there.
struct LocalServer;

impl EndpointTransport for LocalServer {
    fn send(&mut self, _message: &ClientMessage) -> io::Result<()> {
        Ok(())
    }
}

fn negotiation() -> EndpointNegotiation {
    EndpointNegotiation::new(
        vec!["client_shell.surface.set".into()],
        vec![
            crate::protocol::endpoint::SURFACE_INTEREST_CAPABILITY.into(),
            crate::protocol::endpoint::PRESENTATION_EFFECTS_FENCE_CAPABILITY.into(),
            crate::protocol::endpoint::HEALTH_CHECK_CAPABILITY.into(),
        ],
    )
}

fn profile() -> SavedSshEndpoint {
    SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "dev@build.example".into(),
        session: "agents".into(),
        enabled: true,
    }
}

/// What a person sees on screen, as text.
fn screen_text(state: &mut ClientState) -> String {
    let frame = state
        .shell
        .as_mut()
        .unwrap()
        .compose(100, 28)
        .expect("a frame");
    frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn typed_text(messages: &[ClientMessage]) -> String {
    messages
        .iter()
        .filter_map(|message| match message {
            ClientMessage::ClientShellPaneInput { events, .. } => Some(events),
            _ => None,
        })
        .flatten()
        .filter_map(|event| match event {
            ClientPaneInputEvent::Key {
                code: ClientKeyCode::Char(c),
                ..
            } => Some(*c),
            ClientPaneInputEvent::Key {
                code: ClientKeyCode::Enter,
                ..
            } => Some('\n'),
            _ => None,
        })
        .collect()
}

fn pings(messages: &[ClientMessage]) -> usize {
    messages
        .iter()
        .filter(|message| {
            matches!(message, ClientMessage::EndpointControl { kind, .. }
                if kind == crate::protocol::endpoint::HEALTH_PING_KIND)
        })
        .count()
}

/// The far server's snapshot: its boot and, when it reports them, the terminal behind
/// `pane_1`.
fn remote_snapshot(
    boot_id: &str,
    pane_1_terminal: Option<&str>,
) -> crate::protocol::ClientShellSnapshot {
    let mut remote_snapshot = snapshot();
    remote_snapshot.boot_id = boot_id.into();
    remote_snapshot.resource_facts =
        pane_1_terminal.map(|terminal| crate::protocol::ClientShellResourceFacts {
            pane_terminals: Some([("pane_1".to_string(), terminal.to_string())].into()),
            ..Default::default()
        });
    remote_snapshot
}

/// One client, as its loop holds it: a shell showing a saved machine.
struct Client {
    clock: Clock,
    state: ClientState,
    endpoints: EndpointRegistry,
    supervisors: EndpointSupervisors,
    input_clock: InputClock,
    presence: ClientPresence,
    commands: EndpointCommands,
    pending_activation: Option<PendingEndpointActivation>,
    scheduled: Option<ClientLoopEvent>,
    remote: ClientEndpointId,
    far: FarBridge,
    generation: u64,
}

impl Client {
    /// A client with Local and one saved machine, `Build`, on screen.
    fn showing_a_saved_machine() -> Self {
        Self::showing(remote_snapshot("remote-boot", None))
    }

    /// As [`Self::showing_a_saved_machine`], its far server reporting `remote_snapshot`.
    fn showing(remote_snapshot: crate::protocol::ClientShellSnapshot) -> Self {
        let clock = Arc::new(Mutex::new(Instant::now()));
        let now = *clock.lock().unwrap();
        let profile = profile();
        let remote = ClientEndpointId::Ssh(profile.id.clone());
        let mut state = ClientState::test_new();
        let shell = state.shell.as_mut().unwrap();
        shell.set_endpoint_catalog(std::slice::from_ref(&profile));
        shell.set_snapshot(Box::new(snapshot()));
        shell.set_endpoint_status(&remote, ClientEndpointStatus::Online);
        let boot_id = remote_snapshot.boot_id.clone();
        shell.set_endpoint_snapshot_for_generation(&remote, 7, Box::new(remote_snapshot));
        assert!(shell.activate_endpoint_projection(&remote));
        let mut remote_surface = surface();
        remote_surface.boot_id = boot_id;
        shell.set_pane_surface(remote_surface);

        let far = FarBridge::new(&clock);
        let mut endpoints = EndpointRegistry::new(LocalServer, 1, negotiation());
        endpoints.insert(remote.clone(), far.clone(), 7, negotiation(), true);
        assert!(endpoints.set_active(&remote));
        endpoints.mark_ready(&remote, 7);
        let mut supervisors = EndpointSupervisors::new(&[profile], now);
        supervisors.connected_for_test(&remote, 7, now);
        Self {
            clock,
            state,
            endpoints,
            supervisors,
            input_clock: InputClock::new(now),
            presence: ClientPresence::start(),
            commands: EndpointCommands::default(),
            pending_activation: None,
            scheduled: None,
            remote,
            far,
            generation: 7,
        }
    }

    fn now(&self) -> Instant {
        *self.clock.lock().unwrap()
    }

    /// Lets `duration` pass, one timer turn of the client loop per second.
    fn wait(&mut self, duration: Duration) -> Result<(), ClientError> {
        let end = self.now() + duration;
        while self.now() < end {
            let next = (self.now() + Duration::from_secs(1)).min(end);
            *self.clock.lock().unwrap() = next;
            self.timer_turn()?;
        }
        Ok(())
    }

    fn timer_turn(&mut self) -> Result<(), ClientError> {
        let now = self.now();
        // The far server's pong, read by the reader thread.
        if self.endpoints.accepts(&self.remote, self.generation) && self.far.take_pong() {
            self.endpoints.received(&self.remote, self.generation, now);
            self.endpoints.pong_received(&self.remote, self.generation);
        }
        // The reader thread sees EOF once the far bridge exits.
        if self.endpoints.accepts(&self.remote, self.generation) && self.far.reap() {
            self.endpoints.fail(
                &self.remote,
                io::Error::new(io::ErrorKind::UnexpectedEof, "connection was lost"),
            );
        }
        tick_remote_dormancy(
            &mut self.input_clock,
            &mut self.supervisors,
            &mut self.endpoints,
            now,
        );
        self.endpoints.tick_health(now);
        let dormant = self.input_clock.is_dormant();
        handle_transport_failures(
            &mut self.state,
            &mut self.endpoints,
            &mut self.commands,
            &mut self.supervisors,
            &mut self.pending_activation,
            now,
            &DormantLinkPolicy {
                dormant,
                federated: true,
                remote_local: None,
            },
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        )?;
        self.settle();
        Ok(())
    }

    fn settle(&mut self) {
        settle_quiet_links(
            &mut self.state,
            &mut self.endpoints,
            self.pending_activation.is_some() || self.scheduled.is_some(),
        )
    }

    /// Host terminal events, as the client loop's stdin arm takes them.
    fn host_input(&mut self, events: Vec<RawInputEvent>) {
        let now = self.now();
        if crate::client::events_wake_remotes(&events) {
            wake_remotes(
                &mut self.state,
                &mut self.endpoints,
                &mut self.commands,
                &mut self.supervisors,
                &mut self.pending_activation,
                &mut self.input_clock,
                &mut self.presence,
                now,
                crate::client::events_are_person_acts(&events),
                DormantLinkPolicy {
                    dormant: true,
                    federated: true,
                    remote_local: None,
                },
                &AtomicBool::new(false),
                &AtomicBool::new(false),
            )
            .unwrap();
        }
        let outcome = self.state.shell.as_mut().unwrap().handle_raw_events(events);
        self.finish_input(outcome);
    }

    fn finish_input(&mut self, outcome: crate::client::shell::ClientShellInput) {
        let mut prefix_input_source = crate::platform::RealPrefixInputSource::default();
        assert!(!finish_client_shell_input(
            &mut self.state,
            outcome,
            None,
            &mut self.endpoints,
            &mut self.pending_activation,
            &mut self.commands,
            &mut prefix_input_source,
            &mut self.scheduled,
        )
        .unwrap());
        self.settle();
    }

    fn type_keys(&mut self, text: &str) {
        let keys = text
            .chars()
            .map(|c| {
                let code = if c == '\n' {
                    KeyCode::Enter
                } else {
                    KeyCode::Char(c)
                };
                RawInputEvent::Key(crate::input::TerminalKey::new(code, KeyModifiers::NONE))
            })
            .collect();
        self.host_input(keys);
    }

    /// What a supervisor attempt and the surface activation after it leave
    /// behind: a new link to a new far bridge, on screen and taking input.
    fn reconnected(&mut self) -> FarBridge {
        let mut remote_snapshot = snapshot();
        remote_snapshot.boot_id = "remote-boot".into();
        self.reconnected_to(remote_snapshot)
    }

    /// As [`Self::reconnected`], to a far server that reports `remote_snapshot`.
    fn reconnected_to(
        &mut self,
        remote_snapshot: crate::protocol::ClientShellSnapshot,
    ) -> FarBridge {
        self.reconnected_taking(remote_snapshot, usize::MAX)
    }

    /// As [`Self::reconnected_to`], the new link taking `sends` writes before it breaks. The
    /// last settle delivers the held keys.
    fn reconnected_taking(
        &mut self,
        remote_snapshot: crate::protocol::ClientShellSnapshot,
        sends: usize,
    ) -> FarBridge {
        let now = self.now();
        assert!(
            self.supervisors.reconnects_at_for_test(&self.remote, now),
            "the reconnect starts at once"
        );
        self.generation += 1;
        let far = FarBridge::new(&self.clock);
        self.supervisors
            .connected_for_test(&self.remote, self.generation, now);
        self.endpoints.insert(
            self.remote.clone(),
            far.clone(),
            self.generation,
            negotiation(),
            false,
        );
        // Activation runs: input waits for it.
        self.scheduled = Some(ClientLoopEvent::Timer);
        self.settle();
        self.state
            .shell
            .as_mut()
            .unwrap()
            .cache_endpoint_snapshot_inactive_for_generation(
                &self.remote,
                self.generation,
                Box::new(remote_snapshot),
            );
        self.type_keys("s");
        self.endpoints.mark_ready(&self.remote, self.generation);
        // The activation committed.
        self.scheduled = None;
        self.endpoints.set_surface_active(&self.remote, true);
        self.endpoints.unfreeze_input();
        far.sends_left.store(sends, Ordering::Release);
        self.settle();
        self.far = far.clone();
        far
    }

    /// Nothing on screen says the link dropped.
    fn assert_no_drop_shown(&mut self) {
        let shell = self.state.shell.as_ref().unwrap();
        assert!(
            shell.visible_endpoint_notice.is_none(),
            "no notice: {:?}",
            shell.visible_endpoint_notice.as_ref().map(|n| &n.body)
        );
        assert_eq!(
            shell.endpoint_status(&self.remote),
            Some(ClientEndpointStatus::Online)
        );
        assert!(!self.state.presentation_frozen, "the picture stays live");
        let text = screen_text(&mut self.state);
        for drop_text in ["reconnecting", "connection was lost", "unavailable"] {
            assert!(
                !text.contains(drop_text),
                "{drop_text:?} on screen:\n{text}"
            );
        }
        assert!(text.contains("LIVE"), "the last picture stays:\n{text}");
    }
}

// Issue 337 row 1: the far bridge's real idle deadline closes a dormant link;
// two deadlines later the person comes back and the tab just works.
#[test]
fn a_dormant_link_the_far_bridge_closed_comes_back_without_a_visible_drop() {
    let mut client = Client::showing_a_saved_machine();
    client.wait(REMOTE_DORMANT_AFTER).unwrap();
    assert!(client.input_clock.is_dormant());
    client.assert_no_drop_shown();
    client.wait(REMOTE_BRIDGE_IDLE_TIMEOUT).unwrap();
    assert!(client.far.reap(), "the far bridge reaped the idle link");
    assert!(client.endpoints.connection(&client.remote).is_none());
    client.assert_no_drop_shown();
    client.wait(2 * REMOTE_BRIDGE_IDLE_TIMEOUT).unwrap();
    client.assert_no_drop_shown();

    // Focus comes back before the first key: the reconnect starts on it.
    client.host_input(vec![RawInputEvent::OuterFocusGained]);
    client.type_keys("l");
    client.assert_no_drop_shown();
    let far = client.reconnected();
    client.assert_no_drop_shown();
    assert_eq!(
        typed_text(&far.received()),
        "ls",
        "held keys arrive in order"
    );
    client.type_keys("\n");
    assert_eq!(typed_text(&far.received()), "ls\n", "the tab works");
    client.assert_no_drop_shown();
}

/// Fork issue 630: a link that sleeps because nobody uses the window is no loss,
/// so nothing of it is a ghost and no clock runs. A reconnect that fails is one.
#[test]
fn a_sleeping_link_makes_no_ghost() {
    let mut client = Client::showing_a_saved_machine();
    let shell = client.state.shell.as_mut().unwrap();
    shell.config.ghosts = crate::config::GhostsConfig::Away;
    let quiet = |client: &mut Client| {
        let now = client.now();
        let shell = client.state.shell.as_mut().unwrap();
        assert_eq!(shell.ghost_deadline, None);
        assert!(!shell.tick_ghosts(now));
        let mut machines = shell.endpoints.iter();
        assert!(machines.all(|machine| machine.presence() == Presence::Online));
        client.assert_no_drop_shown();
    };
    client.wait(REMOTE_DORMANT_AFTER).unwrap();
    for _ in 0..4 {
        client.wait(REMOTE_BRIDGE_IDLE_TIMEOUT).unwrap();
        quiet(&mut client);
    }
    assert!(client.state.quiet_links.is_lost(&client.remote));
    client.type_keys("l");
    client.reconnected();
    quiet(&mut client);

    client
        .wait(REMOTE_DORMANT_AFTER + 2 * REMOTE_BRIDGE_IDLE_TIMEOUT)
        .unwrap();
    quiet(&mut client);
    client.type_keys("l");
    let now = client.now();
    handle_endpoint_status(
        &mut client.state,
        &mut client.supervisors,
        client.remote.clone(),
        client.generation,
        ClientEndpointStatus::Reconnecting,
        "connection refused".into(),
        now,
        true,
        false,
    )
    .expect("a federated client keeps the tab");
    let shell = client.state.shell.as_ref().unwrap();
    assert_eq!(shell.ghost_deadline, Some(now + HOLD));
}

// Issue 337 row 2 (#260 kept): a dormant client sends its remotes nothing.
#[test]
fn a_dormant_client_sends_no_ping_or_keepalive_frame() {
    let mut client = Client::showing_a_saved_machine();
    client.wait(REMOTE_DORMANT_AFTER).unwrap();
    let before = client.far.received();
    client.wait(3 * REMOTE_BRIDGE_IDLE_TIMEOUT).unwrap();
    assert_eq!(
        client.far.received(),
        before,
        "no frame of any kind while dormant"
    );
    assert!(
        !client
            .supervisors
            .reconnects_at_for_test(&client.remote, client.now()),
        "no reconnect while dormant"
    );
    let far = {
        client.type_keys("l");
        client.reconnected()
    };
    // Awake again, the new link is probed as before.
    client.wait(Duration::from_secs(10)).unwrap();
    assert!(pings(&far.received()) > 0, "pings resume once awake");
    client.assert_no_drop_shown();
}

// Issue 337 row 3 (see #309): keys typed during the reconnect after a real
// loss are delivered, not dropped, and in order.
#[test]
fn the_first_key_after_a_dormant_loss_reaches_the_pane() {
    let mut client = Client::showing_a_saved_machine();
    client.wait(REMOTE_DORMANT_AFTER).unwrap();
    client.endpoints.fail(
        &client.remote,
        io::Error::new(io::ErrorKind::ConnectionReset, "connection reset by peer"),
    );
    client.wait(Duration::from_secs(1)).unwrap();
    client.assert_no_drop_shown();
    client.type_keys("l");
    let far = client.reconnected();
    assert_eq!(typed_text(&far.received()), "ls");
}

// A quiet reconnect that really fails shows the error a loss shows today.
#[test]
fn a_failed_reconnect_after_dormancy_shows_the_usual_error() {
    let mut client = Client::showing_a_saved_machine();
    client
        .wait(REMOTE_DORMANT_AFTER + 2 * REMOTE_BRIDGE_IDLE_TIMEOUT)
        .unwrap();
    client.type_keys("l");
    let remote = client.remote.clone();
    let now = client.now();
    // The loop's own answer to the supervisor's failed attempt.
    handle_endpoint_status(
        &mut client.state,
        &mut client.supervisors,
        remote.clone(),
        client.generation,
        ClientEndpointStatus::Reconnecting,
        "connection refused".into(),
        now,
        true,
        false,
    )
    .expect("a federated client keeps the tab");
    let shell = client.state.shell.as_ref().unwrap();
    assert_eq!(
        shell
            .visible_endpoint_notice
            .as_ref()
            .map(|n| n.body.as_str()),
        Some("Build connection was lost; reconnecting")
    );
    assert_eq!(
        shell.endpoint_status(&remote),
        Some(ClientEndpointStatus::Reconnecting)
    );
    assert!(!client.state.quiet_links.is_lost(&remote));
}

// Issue 337 regression guard: a loss while someone is here shows its error
// at once, as before, and input is not held for it.
#[test]
fn a_loss_while_not_dormant_still_shows_the_error() {
    let mut client = Client::showing_a_saved_machine();
    client.wait(Duration::from_secs(30)).unwrap();
    client.endpoints.fail(
        &client.remote,
        io::Error::new(io::ErrorKind::UnexpectedEof, "connection was lost"),
    );
    client.wait(Duration::from_secs(1)).unwrap();
    let shell = client.state.shell.as_ref().unwrap();
    assert_eq!(
        shell
            .visible_endpoint_notice
            .as_ref()
            .map(|n| n.body.as_str()),
        Some("Build connection was lost; reconnecting")
    );
    assert_eq!(
        shell.endpoint_status(&client.remote),
        Some(ClientEndpointStatus::Reconnecting)
    );
    assert!(client.state.presentation_frozen);
    assert!(!client.state.quiet_links.is_lost(&client.remote));
    let before = client.far.received();
    client.type_keys("l");
    assert_eq!(client.far.received(), before);
}

/// Fork issue 630: with `ui.ghosts` the same loss shows nothing at first to who does not
/// type. After ten seconds the note says it, and Enter ends the wait.
#[test]
fn a_loss_under_ghosts_is_said_by_the_note_after_ten_seconds() {
    let mut client = Client::showing_a_saved_machine();
    let shell = client.state.shell.as_mut().unwrap();
    shell.config.ghosts = crate::config::GhostsConfig::Away;
    client.endpoints.fail(
        &client.remote,
        io::Error::new(io::ErrorKind::UnexpectedEof, "connection was lost"),
    );
    client.timer_turn().unwrap();
    client.state.freeze_presentation();
    let tick = Client::note_tick;
    let before = client.far.received();
    for _ in 0..9 {
        client.move_and_let_go();
        let text = tick(&mut client);
        for said in ["away", "reconnecting", "lost"] {
            assert!(!text.contains(said), "{said:?} on screen:\n{text}");
        }
        assert!(client
            .state
            .shell
            .as_ref()
            .unwrap()
            .visible_endpoint_notice
            .is_none());
        client.wait(Duration::from_secs(1)).unwrap();
    }
    client.wait(Duration::from_secs(1)).unwrap();
    let text = tick(&mut client);
    assert!(text.contains("Build is away"), "{text}");

    // Attempts that failed made the wait long.
    let now = client.now();
    for _ in 0..8 {
        client.supervisors.disconnected(&client.remote, 7, now);
    }
    assert!(!client
        .supervisors
        .reconnects_at_for_test(&client.remote, now));
    assert!(tick(&mut client).contains("next try in 120s"));
    client.type_keys("l\n");
    let shell = client.state.shell.as_mut().unwrap();
    for id in shell.take_machine_retries() {
        client.supervisors.retry_now(&id, now);
    }
    assert!(client
        .supervisors
        .reconnects_at_for_test(&client.remote, now));
    assert_eq!(client.far.received(), before);
}

impl Client {
    /// A machine on screen under `ui.ghosts`, and what reaches this Mac's own server.
    fn with_ghosts() -> (Self, FarBridge) {
        let mut client = Self::showing_a_saved_machine();
        let shell = client.state.shell.as_mut().unwrap();
        shell.config.ghosts = crate::config::GhostsConfig::Away;
        // The program in the pane wants the mouse.
        let mut picture = surface();
        picture.boot_id = "remote-boot".into();
        picture.panes[0].mouse_reporting = true;
        shell.set_pane_surface(picture);
        screen_text(&mut client.state);
        let local = FarBridge::new(&client.clock);
        client.endpoints.insert(
            ClientEndpointId::Local,
            local.clone(),
            1,
            negotiation(),
            true,
        );
        (client, local)
    }

    fn lose_link(&mut self) {
        self.endpoints.fail(
            &self.remote,
            io::Error::new(io::ErrorKind::UnexpectedEof, "connection was lost"),
        );
        self.timer_turn().unwrap();
        self.state.freeze_presentation();
    }

    /// The part of a timer turn that writes the note. What is on screen then.
    fn note_tick(&mut self) -> String {
        let now = self.now();
        let shell = self.state.shell.as_mut().unwrap();
        shell.tick_ghosts(now);
        let supervisors = &self.supervisors;
        shell.tick_pane_note(now, |id| supervisors.next_try(id));
        screen_text(&mut self.state)
    }

    fn pass(&mut self, time: Duration) {
        *self.clock.lock().unwrap() += time;
    }

    /// The pointer over the pane, a turn of the wheel, and a key that comes up.
    fn move_and_let_go(&mut self) {
        let shell = self.state.shell.as_ref().unwrap();
        let hits = &shell.hits.panes;
        let (column, row) = hits.first().map_or((30, 2), |hit| {
            let pane = hit.inner_rect;
            (pane.x + 1, pane.y + 1)
        });
        let mouse = |kind| {
            RawInputEvent::Mouse(crossterm::event::MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            })
        };
        let key = crate::input::TerminalKey::new(KeyCode::Char('l'), KeyModifiers::NONE);
        self.host_input(vec![
            mouse(crossterm::event::MouseEventKind::Moved),
            mouse(crossterm::event::MouseEventKind::ScrollUp),
            RawInputEvent::Key(key.with_kind(crossterm::event::KeyEventKind::Release)),
        ]);
    }
}

/// Fork issue 667: the first thing that is typed and dropped brings the note. Nothing of
/// it reaches a machine, not while the note comes and not when it goes.
#[test]
fn typing_into_a_loss_brings_the_note_and_reaches_nobody() {
    let typed: [Vec<RawInputEvent>; 3] = [
        vec![RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
        ))],
        vec![RawInputEvent::Paste("a".into())],
        vec![RawInputEvent::Text(crate::input::TextCommit::new("a"))],
    ];
    for typed in typed {
        let (mut client, local) = Client::with_ghosts();
        client.type_keys("x");
        let far = client.far.clone();
        client
            .endpoints
            .received(&client.remote, client.generation, client.now());
        client.lose_link();
        client.pass(Duration::from_secs(1));
        client.move_and_let_go();
        assert!(!client.note_tick().contains("away"));
        // The key that was down at the loss comes up.
        let released = ClientPaneInputEvent::Key {
            code: ClientKeyCode::Char('x'),
            modifiers: 0,
            kind: crate::protocol::ClientKeyKind::Release,
            repeat_count: 1,
            shifted_codepoint: None,
            generated_text: None,
            tracks_release: false,
            physical_key_id: None,
            windows_record: None,
        };
        client.finish_input(crate::client::shell::ClientShellInput {
            requests: vec![ClientMessage::ClientShellPaneInput {
                pane_id: "pane_1".into(),
                events: vec![released],
            }],
            ..Default::default()
        });
        assert!(!client.note_tick().contains("away"));

        client.host_input(typed);
        let text = client.note_tick();
        for said in ["Build is away", "what you type goes nowhere"] {
            assert!(text.contains(said), "{said:?} not on screen:\n{text}");
        }
        client.type_keys("b\n");
        client.pass(Duration::from_millis(100));
        assert!(client.note_tick().contains("Build is away"));

        // Back, with the old picture for a moment: it types one more.
        let new = client.reconnected();
        client.type_keys("c");
        assert_eq!(typed_text(&new.received()), "");
        let mut picture = surface();
        picture.boot_id = "remote-boot".into();
        let shell = client.state.shell.as_mut().unwrap();
        shell.set_endpoint_status(&client.remote, ClientEndpointStatus::Online);
        shell.set_pane_surface(picture);
        client.type_keys("d");
        assert_eq!(typed_text(&new.received()), "d", "from here on");
        assert_eq!(typed_text(&far.received()), "x");
        assert_eq!(typed_text(&local.received()), "");
    }
}

/// What was typed last and got no answer may not have arrived. The note comes with the
/// loss, and does not say that it is lost.
#[test]
fn typing_that_got_no_answer_before_a_loss_brings_the_note_with_it() {
    for answered in [false, true] {
        let (mut client, local) = Client::with_ghosts();
        client.type_keys("x");
        let before = client.far.received().len();
        client.move_and_let_go();
        assert!(client.far.received().len() > before, "the mouse gets there");
        if answered {
            client
                .endpoints
                .received(&client.remote, client.generation, client.now());
            client.move_and_let_go();
        }
        client.lose_link();
        let text = client.note_tick();
        assert_eq!(text.contains("Build is away"), !answered, "{text}");
        assert!(
            !text.contains("lost") && !text.contains("not sent"),
            "{text}"
        );
        client.pass(Duration::from_secs(1));
        let new = client.reconnected();
        assert_eq!(typed_text(&new.received()), "", "nothing is sent again");
        assert_eq!(typed_text(&local.received()), "");
    }
}

/// The next loss is another one, and so is that of another machine.
#[test]
fn typing_into_one_loss_says_nothing_about_the_next() {
    let (mut client, _) = Client::with_ghosts();
    client.lose_link();
    client.type_keys("a");
    assert!(client.note_tick().contains("Build is away"));
    client.pass(Duration::from_secs(1));
    client.reconnected();
    let mut picture = surface();
    picture.boot_id = "remote-boot".into();
    let shell = client.state.shell.as_mut().unwrap();
    shell.set_endpoint_status(&client.remote, ClientEndpointStatus::Online);
    shell.set_pane_surface(picture);
    client.pass(Duration::from_secs(2));
    assert!(!client.note_tick().contains("Build is"));
    client.lose_link();
    assert!(!client.note_tick().contains("Build is away"));
    let shell = client.state.shell.as_mut().unwrap();
    shell.typed_into_a_loss(&ClientEndpointId::Local);
    assert!(!client.note_tick().contains("is away"));
    // Also when both were lost in the same moment.
    let shell = client.state.shell.as_mut().unwrap();
    let lost = shell.endpoints.iter().find_map(|known| known.lost_since());
    shell.typed_into_loss = lost.map(|since| (ClientEndpointId::Local, since));
    assert!(shell.typed_into_loss.is_some());
    assert!(!client.note_tick().contains("is away"));
}

/// A `herdr --remote` client: its only endpoint is Local, a socket its
/// launcher forwards over ssh.
fn remote_launcher_client(
    remote_local: Option<&std::path::Path>,
) -> (
    Result<(), ClientError>,
    ClientState,
    EndpointSupervisors,
    Instant,
) {
    let start = Instant::now();
    let mut state = ClientState::test_new();
    state
        .shell
        .as_mut()
        .unwrap()
        .set_snapshot(Box::new(snapshot()));
    let clock = Arc::new(Mutex::new(start));
    let mut endpoints = EndpointRegistry::new(FarBridge::new(&clock), 1, negotiation());
    let mut supervisors = EndpointSupervisors::new(&[], start);
    supervisors.set_local_is_remote(true);
    let mut input_clock = InputClock::new(start);
    let dormant_at = start + REMOTE_DORMANT_AFTER;
    tick_remote_dormancy(
        &mut input_clock,
        &mut supervisors,
        &mut endpoints,
        dormant_at,
    );
    endpoints.fail(
        &ClientEndpointId::Local,
        io::Error::new(io::ErrorKind::UnexpectedEof, "connection was lost"),
    );
    let result = handle_transport_failures(
        &mut state,
        &mut endpoints,
        &mut EndpointCommands::default(),
        &mut supervisors,
        &mut None,
        dormant_at,
        &DormantLinkPolicy {
            dormant: input_clock.is_dormant(),
            federated: false,
            remote_local,
        },
        &AtomicBool::new(false),
        &AtomicBool::new(false),
    );
    (result, state, supervisors, dormant_at)
}

// Issue 337, the `herdr --remote` shape: a dormant loss of its forwarded
// Local no longer ends the tab; the next input reconnects through the
// launcher, which opens a new ssh for it.
#[test]
fn a_remote_launcher_tab_survives_a_dormant_loss_and_reconnects_on_input() {
    let path = std::path::PathBuf::from("herdr-remote-forwarded.sock");
    let (result, state, mut supervisors, dormant_at) = remote_launcher_client(Some(&path));
    assert!(result.is_ok(), "the tab stays");
    assert!(state.quiet_links.is_lost(&ClientEndpointId::Local));
    assert!(state
        .shell
        .as_ref()
        .unwrap()
        .visible_endpoint_notice
        .is_none());
    let later = dormant_at + 2 * REMOTE_BRIDGE_IDLE_TIMEOUT;
    assert!(!supervisors.reconnects_at_for_test(&ClientEndpointId::Local, later));
    supervisors.set_remotes_dormant(false, later);
    assert!(supervisors.reconnects_at_for_test(&ClientEndpointId::Local, later));

    // A server that cannot take a fresh surface ends the tab, as before.
    let (result, _, _, _) = remote_launcher_client(None);
    assert!(matches!(result, Err(ClientError::ConnectionLost(_))));
}

// The same launcher client, once its quiet reconnect itself fails: the status
// the supervisor reports ends the tab (a client that does not reconnect Local
// by itself), while a federated client keeps it and shows the usual error.
#[test]
fn a_failed_quiet_reconnect_of_a_remote_launcher_local_ends_the_tab() {
    let path = std::path::PathBuf::from("herdr-remote-forwarded.sock");
    let local = ClientEndpointId::Local;
    for (federated, ends) in [(false, true), (true, false)] {
        let (result, mut state, mut supervisors, now) = remote_launcher_client(Some(&path));
        assert!(result.is_ok());
        assert!(state.quiet_links.is_lost(&local));
        supervisors.add_local(path.clone(), Some(9), now);
        let outcome = handle_endpoint_status(
            &mut state,
            &mut supervisors,
            local.clone(),
            9,
            ClientEndpointStatus::Reconnecting,
            "connection refused".into(),
            now,
            federated,
            false,
        );
        assert_eq!(
            matches!(outcome, Err(ClientError::ConnectionLost(_))),
            ends,
            "federated={federated}"
        );
    }
}

fn visible_notice(client: &Client) -> Option<String> {
    client
        .state
        .shell
        .as_ref()
        .unwrap()
        .visible_endpoint_notice
        .as_ref()
        .map(|notice| notice.body.clone())
}

// Issue 337 review P1: the far server restarted while the link was away, so a fresh
// shell may sit where the old one was. Keys typed at the kept screen never reach it.
#[test]
fn held_keys_never_reach_a_far_server_that_restarted() {
    let mut client = Client::showing_a_saved_machine();
    client
        .wait(REMOTE_DORMANT_AFTER + REMOTE_BRIDGE_IDLE_TIMEOUT)
        .unwrap();
    assert!(client.endpoints.connection(&client.remote).is_none());
    client.type_keys("l");
    let far = client.reconnected_to(remote_snapshot("remote-boot-2", None));
    assert_eq!(typed_text(&far.received()), "", "no held key is delivered");
    assert_eq!(
        visible_notice(&client).as_deref(),
        Some("Build restarted while the link was away; the keys typed meanwhile were not sent")
    );
    assert!(!client.state.quiet_links.is_lost(&client.remote));
    // The tab works on: what is typed now goes to what is on screen now.
    client.type_keys("x");
    assert_eq!(typed_text(&far.received()), "x");
}

// Issue 337 review P1: the same server, but the pane's terminal was replaced at the same
// pane id while the link was away. Its held keys are dropped too.
#[test]
fn held_keys_never_reach_a_pane_whose_terminal_was_replaced() {
    let mut client = Client::showing(remote_snapshot("remote-boot", Some("term_a")));
    client
        .wait(REMOTE_DORMANT_AFTER + REMOTE_BRIDGE_IDLE_TIMEOUT)
        .unwrap();
    client.type_keys("l");
    let far = client.reconnected_to(remote_snapshot("remote-boot", Some("term_b")));
    assert_eq!(typed_text(&far.received()), "", "no held key is delivered");
    assert_eq!(
        visible_notice(&client).as_deref(),
        Some("Build: the pane started again while the link was away; the keys typed meanwhile were not sent")
    );
}

// The control: the same server and the same terminal take the held keys.
#[test]
fn held_keys_reach_the_same_terminal_after_a_quiet_reconnect() {
    let mut client = Client::showing(remote_snapshot("remote-boot", Some("term_a")));
    client
        .wait(REMOTE_DORMANT_AFTER + REMOTE_BRIDGE_IDLE_TIMEOUT)
        .unwrap();
    client.type_keys("l");
    let far = client.reconnected_to(remote_snapshot("remote-boot", Some("term_a")));
    assert_eq!(typed_text(&far.received()), "ls");
    client.assert_no_drop_shown();
}

// The link breaks again right at the rejoin: the keys held are not dropped silently. The
// flush stops at the failed write, in order, for that endpoint only; its failure takes the
// usual per-endpoint path (the endpoint shows it) and Local keeps taking input.
#[test]
fn a_held_key_the_endpoint_refuses_stops_its_flush_and_fails_only_that_endpoint() {
    let mut client = Client::showing_a_saved_machine();
    client
        .wait(REMOTE_DORMANT_AFTER + REMOTE_BRIDGE_IDLE_TIMEOUT)
        .unwrap();
    client.type_keys("l");
    client.type_keys("q");
    // Held: l, q, and the s typed during the reconnect; the link takes one write.
    let far = client.reconnected_taking(remote_snapshot("remote-boot", None), 1);
    assert_eq!(typed_text(&far.received()), "l", "in order, then stopped");

    client.timer_turn().unwrap();
    assert_eq!(
        typed_text(&far.received()),
        "l",
        "nothing more reaches the far side"
    );
    assert!(
        client.endpoints.connection(&client.remote).is_none(),
        "the failed endpoint is removed by the normal path"
    );
    assert_ne!(
        client
            .state
            .shell
            .as_ref()
            .unwrap()
            .endpoint_status(&client.remote),
        Some(ClientEndpointStatus::Online),
        "the endpoint shows its usual failure status"
    );
    assert!(
        client
            .endpoints
            .connection(&ClientEndpointId::Local)
            .is_some()
            && client.endpoints.send_to(
                &ClientEndpointId::Local,
                &ClientMessage::ClientShellFocus { focused: true }
            ) == EndpointSendOutcome::Sent,
        "Local still takes input"
    );
}

// Issue 337 review P2: EOF removed the connection, then a key came before the timer
// drained the failure. The key is held and the loss stays quiet.
#[test]
fn a_key_between_a_dormant_eof_and_the_timer_is_held_and_the_loss_stays_quiet() {
    let mut client = Client::showing_a_saved_machine();
    client.wait(REMOTE_DORMANT_AFTER).unwrap();
    // The reader thread saw EOF; no timer turn has drained it yet.
    client.endpoints.fail(
        &client.remote,
        io::Error::new(io::ErrorKind::UnexpectedEof, "connection was lost"),
    );
    client.type_keys("l");
    client.wait(Duration::from_secs(1)).unwrap();
    client.assert_no_drop_shown();
    let far = client.reconnected();
    assert_eq!(
        typed_text(&far.received()),
        "ls",
        "the first key is not lost"
    );
    client.assert_no_drop_shown();
}

// Issue 337 review P2: a pane picked in the navigator while the link is quietly away is
// the one activated once it is back, not the endpoint's default.
#[test]
fn a_target_picked_while_the_link_is_quietly_away_is_activated_once_it_is_back() {
    let mut client = Client::showing_a_saved_machine();
    client
        .wait(REMOTE_DORMANT_AFTER + REMOTE_BRIDGE_IDLE_TIMEOUT)
        .unwrap();
    client.host_input(vec![RawInputEvent::OuterFocusGained]);
    let remote = client.remote.clone();
    let picked = Some(ClientEndpointFocusTarget::Pane("pane_2".into()));
    assert!(hold_activation_for_quiet_link(
        &mut client.state,
        &client.endpoints,
        &remote,
        &picked
    ));
    // The reconnect: a new connection, its metadata in, no surface yet.
    let now = client.now();
    client.generation += 1;
    client
        .supervisors
        .connected_for_test(&remote, client.generation, now);
    client.endpoints.insert(
        remote.clone(),
        FarBridge::new(&client.clock),
        client.generation,
        negotiation(),
        false,
    );
    client
        .state
        .shell
        .as_mut()
        .unwrap()
        .cache_endpoint_snapshot_inactive_for_generation(
            &remote,
            client.generation,
            Box::new(remote_snapshot("remote-boot", None)),
        );
    let activation =
        selected_endpoint_activation(&mut client.state, &client.endpoints, remote.clone(), true);
    let Some(ClientLoopEvent::ActivateEndpoint {
        endpoint_id,
        target,
        ..
    }) = activation
    else {
        panic!("the endpoint is activated once it is back");
    };
    assert_eq!(endpoint_id, remote);
    assert_eq!(target, picked, "on the picked pane");
}

// Fork issue 309: one stdin read is one input event, so a reconnect that
// begins between two events of a pasted or typed line cannot cut the line
// in two. Whatever the far side gets of a read is all of it or none of it.
#[cfg(unix)]
#[test]
fn one_stdin_read_reaches_the_far_side_whole_or_not_at_all_across_a_reconnect() {
    let line = "printf 'a b'\n";
    let mut framer = crate::raw_input::RawInputByteFramer::for_host_input();
    let (chunks, held_escape_alt) =
        framer.push_noting_held_escape(line.replace('\n', "\r").as_bytes());
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    assert!(crate::client::input::send_unix_input_chunks(
        chunks,
        held_escape_alt,
        &tx,
        &mut Vec::new(),
        false,
        None,
    ));
    let mut reads = Vec::new();
    while let Ok(ClientLoopEvent::StdinInput { data, .. }) = rx.try_recv() {
        reads.push(data);
    }
    for flip_before in 0..=reads.len() {
        let mut client = Client::showing_a_saved_machine();
        for (index, data) in reads.iter().enumerate() {
            if index == flip_before {
                // The link is gone: the surface no longer takes input.
                client.endpoints.set_surface_active(&client.remote, false);
            }
            client.host_input(crate::raw_input::parse_framed_input(data));
        }
        let got = typed_text(&client.far.received());
        assert!(
            got.is_empty() || got == line,
            "flip before event {flip_before} of {}: the far side got the fragment {got:?}",
            reads.len()
        );
    }
}

impl Client {
    /// The user pastes a picture at the pane on screen, as the client loop's stdin arm takes it.
    fn paste_picture(&mut self) {
        use crate::client::clipboard_images::{finish_image_paste, image_paste};
        let target = self
            .state
            .shell
            .as_ref()
            .unwrap()
            .clipboard_image_target()
            .expect("a pane to paste at");
        let ready =
            crate::client::shell_runtime::active_machine_takes_input(&self.state, &self.endpoints);
        let paste = image_paste(true, None, ready, || {
            Ok(Some(crate::platform::ClipboardImage {
                bytes: vec![7; 1024 * 1024],
                extension: "png",
            }))
        });
        assert!(finish_image_paste(&mut self.state, &mut self.endpoints, target, paste).unwrap());
    }

    fn notice(&self) -> Option<&str> {
        self.state
            .shell
            .as_ref()
            .unwrap()
            .visible_endpoint_notice
            .as_ref()
            .map(|notice| notice.body.as_str())
    }
}

fn pictures(messages: &[ClientMessage]) -> usize {
    messages
        .iter()
        .filter(|message| matches!(message, ClientMessage::ClipboardImage { .. }))
        .count()
}

#[test]
fn a_picture_goes_to_the_machine_on_screen() {
    let mut client = Client::showing_a_saved_machine();
    client.paste_picture();
    client.wait(Duration::from_secs(30)).unwrap();
    assert_eq!(pictures(&client.far.received()), 1);
    assert_eq!(client.notice(), None);
}

#[test]
fn a_link_lost_under_a_picture_says_so_and_names_the_machine() {
    let mut client = Client::showing_a_saved_machine();
    client.paste_picture();
    client.far.closed.store(true, Ordering::Release);
    client.timer_turn().unwrap();
    let notice = client.notice().expect("a notice");
    assert!(notice.starts_with("Build: "), "{notice}");
    assert!(
        notice.contains("while the picture was on its way"),
        "{notice}"
    );
}

#[test]
fn a_picture_pasted_at_a_closed_link_is_refused_and_not_kept() {
    let mut client = Client::showing_a_saved_machine();
    client
        .wait(REMOTE_DORMANT_AFTER + REMOTE_BRIDGE_IDLE_TIMEOUT + Duration::from_secs(5))
        .unwrap();
    client.paste_picture();
    let notice = client.notice().expect("a notice");
    assert!(notice.starts_with("Build: "), "{notice}");
    assert!(notice.contains("takes no input now"), "{notice}");
    assert!(
        client
            .state
            .quiet_links
            .rejoined(&client.remote, None)
            .eq(&crate::client::endpoint::Rejoin::Deliver(Vec::new())),
        "nothing is held for later"
    );
    assert_eq!(pictures(&client.far.received()), 0);
}
