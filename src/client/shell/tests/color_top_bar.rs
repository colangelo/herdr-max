//! The top bar with `ui.bar_style = "color"` (fork issue 543): the tabs in the
//! space's colour, the counters with icons and the notification chip.
use super::*;
use crate::api::schema::Method;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::config::BarStyleConfig;
use crate::protocol::{
    ClientNotificationSummary, ClientPaneTaskSummary, ClientPaneTodoSummary,
    ClientShellResourceFacts, ClientShellTabStatusSegment, ClientTabBarLook,
    ClientTabBarNotification, ClientTabBarStyle, ClientWorkspaceAppearance,
};
use ratatui::buffer::Cell;
use ratatui::style::Color;

const SPACE_ICON: &str = "\u{f0cc6}";
const REMOTE_ICON: &str = "\u{f048b}";
const BRIEFCASE: &str = "\u{f00d6}";
const CHECKBOX: &str = "\u{f0135}";
const BELL: &str = "\u{f009a}";
const PINK: Color = Color::Rgb(0xff, 0x37, 0x5f);
const CYAN: Color = Color::Rgb(0x40, 0xc8, 0xe0);
const W: u16 = 150;

fn appearance(glyph: &str, color: &str) -> ClientWorkspaceAppearance {
    ClientWorkspaceAppearance {
        glyph: Some(glyph.into()),
        color: Some(color.into()),
    }
}

/// The space `herdr` with an icon and a colour, one tab without a name of its
/// own (the active one) and one named `logs`.
fn herdr() -> ClientShellSnapshot {
    let mut projected = snapshot();
    projected.workspaces[0].label = "herdr".into();
    let mut logs = projected.tabs[0].clone();
    logs.tab_id = "tab_2".into();
    logs.number = 2;
    logs.label = "logs".into();
    logs.custom_label = true;
    logs.focused = false;
    projected.tabs.push(logs);
    projected.resource_facts = Some(ClientShellResourceFacts {
        workspace_appearance: Some([("ws_1".into(), appearance(SPACE_ICON, "#ff375f"))].into()),
        ..Default::default()
    });
    projected
}

fn facts(projected: &mut ClientShellSnapshot) -> &mut ClientShellResourceFacts {
    projected.resource_facts.get_or_insert_default()
}

fn state_with(projected: ClientShellSnapshot, bar_style: BarStyleConfig) -> ClientShellState {
    let mut config = ClientShellConfig::from_config(&Config::default());
    config.mobile_width_threshold = 0;
    config.bar_style = bar_style;
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state
}

/// The cells of the top bar, from the first tab on.
fn bar(state: &mut ClientShellState, width: u16) -> Vec<Cell> {
    let frame = state.compose(width, 20).expect("frame");
    let buffer = frame.to_ratatui_buffer().expect("buffer");
    let left = state.layout(width, 20).tab_bar.x;
    (left..width).map(|x| buffer[(x, 0)].clone()).collect()
}

fn text(row: &[Cell]) -> String {
    row.iter().map(Cell::symbol).collect()
}

fn cell<'a>(row: &'a [Cell], needle: &str) -> &'a Cell {
    (0..row.len())
        .find(|&start| text(&row[start..]).starts_with(needle))
        .map(|start| &row[start])
        .unwrap_or_else(|| panic!("{needle:?} not in {:?}", text(row)))
}

fn is_bold(cell: &Cell) -> bool {
    cell.modifier.contains(Modifier::BOLD)
}

fn click(state: &mut ClientShellState, rect: Rect) -> Vec<Method> {
    [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ]
    .into_iter()
    .flat_map(|kind| {
        state
            .handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                kind,
                column: rect.right() - 1,
                row: rect.y,
                modifiers: KeyModifiers::empty(),
            })])
            .actions
    })
    .filter_map(|action| match action {
        ClientShellAction::Endpoint { request, .. } => Some(request.method),
        _ => None,
    })
    .collect()
}

#[test]
fn the_active_tab_takes_the_icon_and_colour_of_its_space() {
    let mut state = state_with(herdr(), BarStyleConfig::Color);
    let row = bar(&mut state, W);
    let palette = state.config.palette.clone();
    assert!(
        text(&row).starts_with(&format!(" {SPACE_ICON}  1 herdr   logs   + ")),
        "{:?}",
        text(&row)
    );
    for needle in [SPACE_ICON, "1 herdr"] {
        let active = cell(&row, needle);
        assert_eq!((active.fg, active.bg), (PINK, palette.panel_bg));
        assert!(is_bold(active));
    }
    let other = cell(&row, "logs");
    assert_eq!((other.fg, other.bg), (palette.overlay0, palette.panel_bg));
    assert!(!is_bold(other));
    let plus = cell(&row, "+");
    assert_eq!((plus.fg, plus.bg), (palette.green, palette.panel_bg));
    assert!(is_bold(plus));

    // The click areas are the drawn labels: each holds its own text.
    let left = state.layout(W, 20).tab_bar.x;
    let drawn = |rect: Rect| {
        let start = usize::from(rect.x - left);
        text(&row[start..start + usize::from(rect.width)])
            .trim()
            .to_owned()
    };
    let tabs = state.hits.tabs.clone();
    assert_eq!(drawn(tabs[0].0), format!("{SPACE_ICON}  1 herdr"));
    assert_eq!(drawn(tabs[1].0), "logs");
    assert_eq!(drawn(state.hits.new_tab), "+");
    let requests = click(&mut state, tabs[1].0);
    assert!(
        matches!(&requests[..], [Method::TabFocus(target)] if target.tab_id == "tab_2"),
        "{requests:?}"
    );
}

#[test]
fn a_named_active_tab_keeps_its_name_and_an_unnamed_other_tab_names_the_space() {
    let mut projected = herdr();
    projected.tabs[0].focused = false;
    projected.tabs[1].focused = true;
    projected.tabs[1].zoomed = true;
    projected.focused_tab_id = Some("tab_2".into());
    let mut state = state_with(projected, BarStyleConfig::Color);
    let row = bar(&mut state, W);
    assert!(
        text(&row).starts_with(&format!(" 1 herdr   {SPACE_ICON}  logs Z   + ")),
        "{:?}",
        text(&row)
    );
    assert_eq!(cell(&row, "logs").fg, PINK);
    assert_eq!(cell(&row, "1 herdr").fg, state.config.palette.overlay0);
}

#[test]
fn an_active_tab_of_a_space_without_a_colour_takes_the_accent() {
    let mut projected = herdr();
    facts(&mut projected).workspace_appearance = None;
    let mut state = state_with(projected, BarStyleConfig::Color);
    let row = bar(&mut state, W);
    assert!(text(&row).starts_with(" 1 herdr   logs   + "));
    let active = cell(&row, "1 herdr");
    assert_eq!(active.fg, state.config.palette.accent);
    assert!(is_bold(active));

    // An icon alone, and an emoji that already fills two cells.
    let mut projected = herdr();
    facts(&mut projected).workspace_appearance = Some(
        [(
            "ws_1".into(),
            ClientWorkspaceAppearance {
                glyph: Some("🐑".into()),
                color: None,
            },
        )]
        .into(),
    );
    let mut state = state_with(projected, BarStyleConfig::Color);
    let row = bar(&mut state, W);
    let at = row.iter().position(|cell| cell.symbol() == "🐑").unwrap();
    assert_eq!(row[at + 3].symbol(), "1", "one cell after a wide icon");
    assert_eq!(row[at].fg, state.config.palette.accent);
}

/// More tabs than fit: the widths that scroll the strip are the drawn ones.
#[test]
fn coloured_tabs_scroll_by_their_drawn_width() {
    let mut projected = herdr();
    for number in 3..=14 {
        let mut tab = projected.tabs[1].clone();
        tab.tab_id = format!("tab_{number}");
        tab.number = number;
        tab.label = number.to_string();
        tab.custom_label = false;
        projected.tabs.push(tab);
    }
    for tab in &mut projected.tabs {
        tab.focused = tab.number == 14;
    }
    projected.focused_tab_id = Some("tab_14".into());
    let mut state = state_with(projected.clone(), BarStyleConfig::Color);
    let row = bar(&mut state, 100);
    assert!(text(&row).contains(&format!("{SPACE_ICON}  14 herdr")));
    assert!(state.hits.tab_scroll_left.width > 0 && state.hits.tab_scroll_right.width > 0);
    let (last, id) = state.hits.tabs.last().cloned().unwrap();
    assert_eq!(id, "tab_14");
    assert_eq!(
        usize::from(last.width),
        format!(" {SPACE_ICON}  14 herdr ").chars().count()
    );
    assert!(last.right() <= state.hits.tab_scroll_right.x);

    // A tab wider than the strip is cut, and the `…` before it spares its icon.
    projected.workspaces[0].label = "a-long-space-name-".repeat(5);
    let mut state = state_with(projected, BarStyleConfig::Color);
    let row = text(&bar(&mut state, 80));
    assert!(
        row.contains(&format!("…{SPACE_ICON}  14 a-long")),
        "{row:?}"
    );
}

fn with_counts(unread: usize, unread_attention: Option<usize>) -> ClientShellSnapshot {
    let mut projected = herdr();
    let facts = facts(&mut projected);
    facts.notifications = Some(ClientNotificationSummary {
        total: 200,
        unread,
        unread_attention,
        ..Default::default()
    });
    facts.pane_todos = Some(
        [(
            "pane_1".into(),
            ClientPaneTodoSummary {
                total: 2,
                open: 2,
                highest_priority: Some("high".into()),
                ..Default::default()
            },
        )]
        .into(),
    );
    facts.pane_tasks = Some(
        [(
            "pane_1".into(),
            ClientPaneTaskSummary {
                open: 10,
                ..Default::default()
            },
        )]
        .into(),
    );
    projected
}

#[test]
fn the_bell_counts_needs_you_apart() {
    let mut state = state_with(with_counts(73, Some(1)), BarStyleConfig::Color);
    let row = bar(&mut state, W);
    let palette = state.config.palette.clone();
    let counters = format!(" {BRIEFCASE}  10  {CHECKBOX}  2  {BELL}  1 + 72 ");
    assert!(text(&row).ends_with(&counters), "{:?}", text(&row));
    assert_eq!(cell(&row, BRIEFCASE).fg, palette.teal);
    assert_eq!(cell(&row, CHECKBOX).fg, palette.red, "the todo priority");
    for needle in [BELL, "1 + 72"] {
        assert_eq!(cell(&row, needle).fg, palette.red);
        assert!(is_bold(cell(&row, needle)));
    }
    let others = cell(&row, "+ 72");
    assert_eq!(others.fg, palette.overlay0);
    assert!(!is_bold(others));

    // Each click area holds what is drawn for it, edge to edge.
    let bell = state.hits.notification_indicator;
    assert_eq!(bell.right(), W);
    assert_eq!(
        usize::from(bell.width),
        format!(" {BELL}  1 + 72 ").chars().count()
    );
    assert_eq!(state.hits.todo_board.right(), bell.x);
    assert_eq!(state.hits.work_count.right(), state.hits.todo_board.x);

    let ending = |unread, attention| {
        let mut state = state_with(with_counts(unread, attention), BarStyleConfig::Color);
        let row = bar(&mut state, W);
        let start = row.iter().position(|cell| cell.symbol() == BELL).unwrap();
        (
            text(&row[start..]),
            row[start].fg,
            row.get(start + 3).map(|cell| cell.fg),
        )
    };
    // Only one of the two kinds, none, and a full log.
    assert_eq!(ending(3, Some(3)).0, format!("{BELL}  3 "));
    let (drawn, icon, count) = ending(5, Some(0));
    assert_eq!(drawn, format!("{BELL}  + 5 "));
    assert_eq!((icon, count), (palette.accent, Some(palette.overlay0)));
    let (drawn, icon, _) = ending(0, Some(0));
    assert_eq!((drawn, icon), (format!("{BELL} "), palette.overlay1));
    assert_eq!(ending(400, Some(150)).0, format!("{BELL}  99+ + 99+ "));

    // A server that does not count them apart: one number in the accent.
    let (drawn, icon, count) = ending(73, None);
    assert_eq!(drawn, format!("{BELL}  73 "));
    assert_eq!((icon, count), (palette.accent, Some(palette.accent)));
}

#[test]
fn the_floating_bell_counts_needs_you_apart_too() {
    let mut state = state_with(with_counts(73, Some(1)), BarStyleConfig::Color);
    state.config.notification_center_position =
        crate::config::NotificationCenterPositionConfig::BottomRight;
    let frame = state.compose(W, 20).unwrap();
    let rect = state.hits.notification_indicator;
    assert_eq!((rect.right(), rect.bottom()), (W, 20));
    let buffer = frame.to_ratatui_buffer().unwrap();
    let drawn: String = (rect.x..rect.right())
        .map(|x| buffer[(x, rect.y)].symbol())
        .collect();
    assert_eq!(drawn, format!(" {BELL}  1 + 72 "));
}

fn event(kind: SemanticNotificationKind, title: &str, body: &str) -> SemanticNotification {
    SemanticNotification {
        kind,
        title: title.into(),
        body: Some(body.into()),
        sound: None,
        agent: None,
        workspace_id: Some("ws_1".into()),
        tab_id: None,
        pane_id: None,
        position: None,
    }
}

/// A load pill with the notification entry before it.
fn with_chip_slot(look: Option<&str>) -> ClientShellSnapshot {
    let mut projected = herdr();
    projected.tab_bar_right = vec![ClientShellTabStatusSegment {
        text: "L  1.52".into(),
        accent: false,
    }];
    let facts = facts(&mut projected);
    facts.tab_bar_styles = Some(vec![ClientTabBarStyle {
        bg: Some("#61afef".into()),
        icon: Some("L".into()),
        ..Default::default()
    }]);
    facts.tab_bar_look = look.map(|look| ClientTabBarLook {
        look: look.into(),
        value_bg: Some("#31353f".into()),
        value_fg: None,
    });
    facts.tab_bar_notification = Some(ClientTabBarNotification {
        position: 0,
        style: ClientTabBarStyle::default(),
    });
    projected
}

fn show(state: &mut ClientShellState, endpoint_id: ClientEndpointId, event: SemanticNotification) {
    state.visible_notification = Some(ClientVisibleNotification {
        endpoint_id,
        event,
        deadline: None,
    });
}

/// The drawn chip: its cells and its text, by its click area.
fn chip(state: &mut ClientShellState) -> (Vec<Cell>, String) {
    let row = bar(state, W);
    let left = state.layout(W, 20).tab_bar.x;
    let rect = state.hits.notification_chip;
    assert!(!rect.is_empty(), "no chip in {:?}", text(&row));
    let start = usize::from(rect.x - left);
    let cells = row[start..start + usize::from(rect.width)].to_vec();
    let drawn = text(&cells);
    (cells, drawn)
}

#[test]
fn the_chip_names_kind_and_space() {
    for look in [None, Some("chip")] {
        let mut state = state_with(with_chip_slot(look), BarStyleConfig::Color);
        let palette = state.config.palette.clone();
        show(
            &mut state,
            ClientEndpointId::Local,
            event(
                SemanticNotificationKind::NeedsAttention,
                "codex needs attention",
                "herdr · 1 · logs",
            ),
        );
        let (cells, drawn) = chip(&mut state);
        assert_eq!(
            drawn,
            format!(" {BELL}  needs you  {SPACE_ICON}  herdr · codex · logs ")
        );
        for (needle, colour) in [
            (BELL, palette.red),
            ("needs you", palette.red),
            (SPACE_ICON, PINK),
            ("herdr", PINK),
        ] {
            assert_eq!(cell(&cells, needle).fg, colour, "{needle}");
            assert!(is_bold(cell(&cells, needle)), "{needle}");
        }
        assert_eq!(cell(&cells, "· codex").fg, palette.overlay0);
        assert!(
            cells.iter().all(|cell| cell.bg == palette.panel_bg),
            "coloured text, no fill"
        );

        // The agent is named like its space: the name is said once.
        show(
            &mut state,
            ClientEndpointId::Local,
            event(
                SemanticNotificationKind::Finished,
                "herdr finished",
                "herdr · 1",
            ),
        );
        let (cells, drawn) = chip(&mut state);
        assert_eq!(drawn, format!(" {BELL}  finished  {SPACE_ICON}  herdr "));
        assert_eq!(cell(&cells, "finished").fg, palette.green);
    }
}

#[test]
fn the_chip_is_cut_to_its_width_from_the_right() {
    let mut projected = with_chip_slot(None);
    projected.workspaces[0].label = "a-space-with-quite-a-long-name-indeed".into();
    let mut state = state_with(projected, BarStyleConfig::Color);
    show(
        &mut state,
        ClientEndpointId::Local,
        event(SemanticNotificationKind::Finished, "codex finished", ""),
    );
    let (_, drawn) = chip(&mut state);
    let value = drawn.trim().trim_start_matches(BELL).trim_start();
    assert_eq!(value.chars().count(), 40);
    assert!(value.starts_with("finished  "), "{value:?}");
    assert!(value.ends_with('…'), "{value:?}");
}

#[test]
fn the_chip_takes_the_space_from_the_machine_that_sent_it() {
    let mut state = state_with(with_chip_slot(None), BarStyleConfig::Color);
    let profile = SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "build".into(),
        session: "agents".into(),
        enabled: true,
    };
    let build = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    let infra = || {
        event(
            SemanticNotificationKind::NeedsAttention,
            "codex needs attention",
            "infra · 1",
        )
    };

    // Before that machine's spaces are known: the text it has now.
    show(&mut state, build.clone(), infra());
    let (cells, drawn) = chip(&mut state);
    assert_eq!(
        drawn,
        format!(" {BELL}  codex needs attention · infra · 1 ")
    );
    assert_eq!(cell(&cells, BELL).fg, state.config.palette.red);

    // The same space id as the local `herdr`, on the other machine.
    state.set_endpoint_status(&build, ClientEndpointStatus::Online);
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.workspaces[0].label = "infra".into();
    facts(&mut remote).workspace_appearance =
        Some([("ws_1".into(), appearance(REMOTE_ICON, "#40c8e0"))].into());
    state.set_endpoint_snapshot(&build, Box::new(remote));
    show(&mut state, build, infra());
    let (cells, drawn) = chip(&mut state);
    assert_eq!(
        drawn,
        format!(" {BELL}  needs you  {REMOTE_ICON}  infra · codex ")
    );
    assert_eq!(cell(&cells, "infra").fg, CYAN);
}

/// A toast that is no agent's change of state (a refused pane move, a saved
/// answer) is shown as it is: "needs you" would not be true.
#[test]
fn the_chip_does_not_call_feedback_needs_you() {
    let mut state = state_with(with_chip_slot(None), BarStyleConfig::Color);
    state.push_feedback_toast("layout applied", "two columns");
    let (_, drawn) = chip(&mut state);
    assert_eq!(drawn, format!(" {BELL}  layout applied · two columns "));
}

#[test]
fn plain_keeps_the_bar_as_it_was() {
    let mut projected = with_chip_slot(None);
    projected.resource_facts = with_counts(73, Some(1)).resource_facts.map(|facts| {
        let slot = with_chip_slot(None).resource_facts.unwrap_or_default();
        ClientShellResourceFacts {
            tab_bar_styles: slot.tab_bar_styles,
            tab_bar_notification: slot.tab_bar_notification,
            ..facts
        }
    });
    let mut state = state_with(projected, BarStyleConfig::Plain);
    show(
        &mut state,
        ClientEndpointId::Local,
        event(
            SemanticNotificationKind::Finished,
            "codex finished",
            "herdr · 1",
        ),
    );
    let row = bar(&mut state, W);
    let drawn = text(&row);
    assert!(drawn.starts_with("   1       logs    + "), "{drawn:?}");
    assert!(drawn.contains(" codex finished · herdr · 1 "), "{drawn:?}");
    assert!(drawn.ends_with(" ω 10  τ 2  и 73 "), "{drawn:?}");
}
