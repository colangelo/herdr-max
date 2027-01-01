//! Notes in the tab bar (fork issues 724, 725).
use super::*;
use crate::api::schema::Method;
use crate::client::endpoint::ProfileId;
use crate::config::{BarStyleConfig, TabBarStyleConfig};
use crate::protocol::{ClientNote, ClientNotificationSummary, ClientShellResourceFacts};

const W: u16 = 160;
const PLAIN: (TabBarStyleConfig, BarStyleConfig) =
    (TabBarStyleConfig::Classic, BarStyleConfig::Plain);
const LOOKS: [(TabBarStyleConfig, BarStyleConfig); 3] = [
    PLAIN,
    (TabBarStyleConfig::Classic, BarStyleConfig::Color),
    (TabBarStyleConfig::Coins, BarStyleConfig::Color),
];

fn note(level: &str, update: bool) -> ClientNote {
    ClientNote {
        id: 5,
        title: "build failed".into(),
        body: "api".into(),
        level: level.into(),
        update,
        pane_id: None,
    }
}

fn state(
    look: (TabBarStyleConfig, BarStyleConfig),
    latest: Option<ClientNote>,
    kept: Option<ClientNote>,
) -> ClientShellState {
    let mut config = ClientShellConfig::from_config(&Config::default());
    config.mobile_width_threshold = 0;
    (config.tab_bar_style, config.bar_style) = look;
    let mut state = ClientShellState::new(config);
    let mut projected = snapshot();
    projected.resource_facts = Some(ClientShellResourceFacts {
        notifications: Some(ClientNotificationSummary {
            total: 1,
            unread: 1,
            latest_id: 5,
            latest_note: latest,
            kept_note: kept,
            ..Default::default()
        }),
        ..Default::default()
    });
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state
}

/// The drawn chip: its text and the fill under it.
fn chip(state: &mut ClientShellState) -> Option<(String, ratatui::style::Color)> {
    let buffer = state.compose(W, 20)?.to_ratatui_buffer()?;
    let rect = state.hits.notification_chip;
    (!rect.is_empty()).then(|| {
        let text = (rect.x..rect.right())
            .map(|x| buffer[(x, rect.y)].symbol())
            .collect::<String>();
        (text, buffer[(rect.x + rect.width / 2, rect.y)].bg)
    })
}

#[test]
fn a_kept_note_is_filled_with_its_level_in_every_look_without_an_entry_for_it() {
    for look in LOOKS {
        let palette = state(look, None, None).config.palette.clone();
        for (level, colour) in [
            ("info", palette.accent),
            ("success", palette.green),
            ("warning", palette.yellow),
            ("error", palette.red),
            ("later", palette.accent),
        ] {
            let mut state = state(look, None, Some(note(level, false)));
            let (text, fill) = chip(&mut state).expect("a chip");
            assert!(text.contains("build failed · api"), "{look:?}: {text}");
            assert_eq!(fill, colour, "{look:?} {level}");
        }
        assert_eq!(chip(&mut state(look, None, None)), None);
    }
}

#[test]
fn a_note_that_is_not_kept_takes_the_colour_of_its_level() {
    let mut state = state(LOOKS[2], Some(note("error", false)), None);
    state
        .snapshot
        .as_mut()
        .and_then(|snapshot| snapshot.resource_facts.as_mut())
        .unwrap()
        .tab_bar_notification = Some(Default::default());
    state.visible_notification = Some(ClientVisibleNotification {
        endpoint_id: ClientEndpointId::Local,
        event: SemanticNotification {
            kind: SemanticNotificationKind::Custom,
            title: "build failed".into(),
            body: None,
            sound: None,
            agent: None,
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            position: None,
        },
        deadline: None,
    });
    let red = state.config.palette.red;
    assert_eq!(chip(&mut state).expect("a chip").1, red);

    // A click in its few seconds counts as reading it, and ends them.
    assert!(matches!(
        click(&mut state).as_slice(),
        [Method::NotificationList(_), Method::NotificationMarkSeen(read)] if read.id == Some(5)
    ));
    assert!(state.visible_notification.is_none());
}

/// Clicks the chip and returns what the window asks the server for.
fn click(state: &mut ClientShellState) -> Vec<Method> {
    let rect = state.hits.notification_chip;
    let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + 2,
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    outcome
        .actions
        .into_iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => Some(request.method),
            _ => None,
        })
        .collect()
}

#[test]
fn a_click_opens_the_note_and_marks_that_one_read() {
    for look in LOOKS {
        let mut state = state(look, None, Some(note("info", true)));
        chip(&mut state).expect("a chip");
        let methods = click(&mut state);
        assert!(
            matches!(methods.as_slice(), [Method::NotificationList(_), Method::NotificationMarkSeen(params)]
                if params.id == Some(5)),
            "{methods:?}"
        );
        assert!(matches!(
            state.overlay,
            Some(ClientShellOverlay::NotificationCenter(_))
        ));
    }
}

#[test]
fn a_click_on_a_note_about_a_pane_goes_there() {
    let mut about = note("error", false);
    about.pane_id = Some("pane_1".into());
    let mut state = state(LOOKS[2], None, Some(about));
    chip(&mut state).expect("a chip");
    let methods = click(&mut state);
    assert!(
        matches!(methods.as_slice(), [Method::NotificationMarkSeen(read), Method::PaneFocus(pane)]
            if read.id == Some(5) && pane.pane_id == "pane_1"),
        "{methods:?}"
    );
    assert!(state.overlay.is_none());
}

/// Every machine tells the same news after an update.
#[test]
fn the_note_of_an_update_is_shown_for_the_windows_own_server_alone() {
    let mut state = state(PLAIN, None, Some(note("info", true)));
    assert!(state.kept_note().is_some());
    state.active_endpoint_id =
        ClientEndpointId::Ssh(ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap());
    assert!(state.kept_note().is_none());
}
