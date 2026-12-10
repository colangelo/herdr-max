//! Styled `tab_bar_right` pills with Powerline arrows (fork issue 502).
use super::*;
use crate::protocol::{
    ClientShellResourceFacts, ClientShellTabStatusSegment, ClientTabBarLook, ClientTabBarStyle,
};
use ratatui::style::Color;

const LEFT_ARROW: &str = "\u{e0b2}";

fn segment(text: &str) -> ClientShellTabStatusSegment {
    ClientShellTabStatusSegment {
        text: text.into(),
        accent: false,
    }
}

fn pill(fg: Option<&str>, bg: Option<&str>) -> ClientTabBarStyle {
    ClientTabBarStyle {
        fg: fg.map(str::to_owned),
        bg: bg.map(str::to_owned),
        italic: false,
        ..Default::default()
    }
}

fn with_status(
    segments: Vec<ClientShellTabStatusSegment>,
    separator: &str,
    styles: Option<Vec<ClientTabBarStyle>>,
) -> ClientShellSnapshot {
    let mut projected = snapshot();
    projected.tab_bar_right = segments;
    projected.tab_bar_right_separator = separator.into();
    projected.resource_facts = Some(ClientShellResourceFacts {
        tab_bar_styles: styles,
        ..Default::default()
    });
    projected
}

fn top_row(projected: ClientShellSnapshot, width: u16) -> Vec<ratatui::buffer::Cell> {
    let mut config = ClientShellConfig::from_config(&Config::default());
    config.mobile_width_threshold = 0;
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    let frame = state.compose(width, 20).expect("frame");
    let buffer = frame.to_ratatui_buffer().expect("buffer");
    (0..width)
        .map(|x| buffer.cell((x, 0)).expect("cell").clone())
        .collect()
}

fn row_text(row: &[ratatui::buffer::Cell]) -> String {
    row.iter().map(|cell| cell.symbol()).collect()
}

fn position(row: &[ratatui::buffer::Cell], needle: &str) -> usize {
    let symbols: Vec<&str> = row.iter().map(|cell| cell.symbol()).collect();
    (0..symbols.len())
        .find(|&start| symbols[start..].concat().starts_with(needle))
        .unwrap_or_else(|| panic!("{needle:?} not in {:?}", row_text(row)))
}

#[test]
fn coloured_segments_draw_as_pills_with_arrows_between_them() {
    let row = top_row(
        with_status(
            vec![segment("L 1.00"), segment("2d·3h·4m")],
            LEFT_ARROW,
            Some(vec![
                pill(Some("#ffffff"), Some("#112233")),
                pill(None, Some("#ddeeff")),
            ]),
        ),
        120,
    );
    // Arrow, pill, arrow, pill: the block opens with an arrow off the bar.
    let first = position(&row, "L 1.00");
    let cell = &row[first];
    assert_eq!(cell.bg, Color::Rgb(0x11, 0x22, 0x33));
    assert_eq!(cell.fg, Color::Rgb(255, 255, 255));
    assert_eq!(row[first - 1].symbol(), " ", "pill padding");
    assert_eq!(row[first - 1].bg, Color::Rgb(0x11, 0x22, 0x33));
    assert_eq!(row[first - 2].symbol(), LEFT_ARROW);
    assert_eq!(row[first - 2].fg, Color::Rgb(0x11, 0x22, 0x33));

    let second = position(&row, "2d·3h·4m");
    assert_eq!(row[second].bg, Color::Rgb(0xdd, 0xee, 0xff));
    assert_eq!(row[second].fg, Color::Black, "light pill gets dark text");
    // Between the pills a left arrow: next pill colour over the previous one.
    let between = row[first..second]
        .iter()
        .find(|cell| cell.symbol() == LEFT_ARROW)
        .expect("separator arrow");
    assert_eq!(between.fg, Color::Rgb(0xdd, 0xee, 0xff));
    assert_eq!(between.bg, Color::Rgb(0x11, 0x22, 0x33));
    // The block also ends in a left arrow, a notch of the bar cut into the last pill
    // (fork issue 503).
    let end = second + "2d·3h·4m".chars().count() + 1;
    assert_eq!(row[end].symbol(), LEFT_ARROW, "closing arrow");
    assert_eq!(row[end].bg, Color::Rgb(0xdd, 0xee, 0xff));
    assert_ne!(row[end].fg, Color::Rgb(0xdd, 0xee, 0xff));
}

#[test]
fn without_styles_the_bar_is_the_plain_one() {
    let segments = vec![segment("host"), segment("12:00")];
    let plain = top_row(with_status(segments.clone(), " · ", None), 100);
    assert!(row_text(&plain).contains("host · 12:00"));
    // A style list of the wrong length is ignored, not misapplied.
    let stale = top_row(
        with_status(segments, " · ", Some(vec![pill(None, Some("#ff0000"))])),
        100,
    );
    assert_eq!(row_text(&plain), row_text(&stale));
    let host = position(&stale, "host");
    assert_ne!(stale[host].bg, Color::Rgb(255, 0, 0));
}

#[test]
fn a_colour_the_client_cannot_read_leaves_the_segment_plain() {
    let row = top_row(
        with_status(
            vec![segment("host")],
            " ",
            Some(vec![pill(Some("nonsense"), Some("not-a-colour"))]),
        ),
        100,
    );
    let host = position(&row, "host");
    assert_eq!(row[host - 1].symbol(), " ");
    assert!(row_text(&row).contains(" host"));
    assert_ne!(row[host].fg, Color::Cyan, "no fallback colour is invented");
}

#[test]
fn a_narrow_bar_drops_the_leftmost_segments_then_all_of_them() {
    let segments = vec![segment("FIRST"), segment("SECOND"), segment("LAST")];
    let styles = Some(vec![
        pill(None, Some("#101010")),
        pill(None, Some("#202020")),
        pill(None, Some("#303030")),
    ]);
    let projected = with_status(segments, LEFT_ARROW, styles);
    // How many of the three segments survive at each width, narrowing.
    let shown = |width: u16| {
        let text = row_text(&top_row(projected.clone(), width));
        ["FIRST", "SECOND", "LAST"]
            .iter()
            .filter(|name| text.contains(**name))
            .count()
    };
    let counts: Vec<usize> = (20..=200).rev().map(shown).collect();
    assert_eq!(counts[0], 3, "a wide bar shows everything");
    assert!(
        counts.windows(2).all(|pair| pair[0] >= pair[1]),
        "{counts:?}"
    );
    assert!(counts.contains(&2) && counts.contains(&1), "{counts:?}");
    // The one that stays longest is the rightmost.
    let last_only = (20..=200u16)
        .rev()
        .find(|&width| shown(width) == 1)
        .expect("a width with one segment");
    let text = row_text(&top_row(projected.clone(), last_only));
    assert!(
        text.contains("LAST") && !text.contains("SECOND"),
        "{text:?}"
    );
    // Tabs win entirely when nothing fits.
    assert_eq!(*counts.last().unwrap(), 0);
}

#[test]
fn an_italic_style_draws_the_value_in_italics() {
    let mut italic = pill(None, Some("#112233"));
    italic.italic = true;
    let row = top_row(
        with_status(
            vec![segment("1d·2h·3m"), segment("19:54")],
            LEFT_ARROW,
            Some(vec![italic, pill(None, Some("#445566"))]),
        ),
        120,
    );
    let up = position(&row, "1d·2h·3m");
    assert!(row[up].modifier.contains(ratatui::style::Modifier::ITALIC));
    let clock = position(&row, "19:54");
    assert!(!row[clock]
        .modifier
        .contains(ratatui::style::Modifier::ITALIC));
}

fn chip_entry(icon: Option<&str>, bg: Option<&str>) -> ClientTabBarStyle {
    ClientTabBarStyle {
        bg: bg.map(str::to_owned),
        icon: icon.map(str::to_owned),
        ..Default::default()
    }
}

fn chip_status(
    segments: Vec<ClientShellTabStatusSegment>,
    styles: Vec<ClientTabBarStyle>,
) -> ClientShellSnapshot {
    let mut projected = with_status(segments, " · ", Some(styles));
    if let Some(facts) = projected.resource_facts.as_mut() {
        facts.tab_bar_look = Some(ClientTabBarLook {
            look: "chip".into(),
            value_bg: Some("#31353f".into()),
            value_fg: Some("#abb2bf".into()),
        });
    }
    projected
}

#[test]
fn chip_look_draws_the_icon_on_the_entry_colour_and_the_value_on_the_neutral_area() {
    let row = top_row(
        chip_status(
            vec![segment("I  1.52"), segment("J  m4m")],
            vec![
                chip_entry(Some("I"), Some("#61afef")),
                ClientTabBarStyle {
                    value_fg: Some("#112233".into()),
                    italic: true,
                    ..chip_entry(Some("J"), Some("#d78700"))
                },
            ],
        ),
        120,
    );
    let grey = Color::Rgb(0x31, 0x35, 0x3f);
    let chip = Color::Rgb(0x61, 0xaf, 0xef);
    let icon = position(&row, "I");
    // The chip: the icon on the entry colour with a readable text colour.
    assert_eq!(row[icon].bg, chip);
    assert_ne!(row[icon].fg, chip);
    // The arrow into the chip: chip colour over the bar (first entry).
    assert_eq!(row[icon - 2].symbol(), LEFT_ARROW);
    assert_eq!(row[icon - 2].fg, chip);
    assert_ne!(row[icon - 2].bg, chip);
    // The notch into the value area: grey over the chip.
    assert_eq!(row[icon + 2].symbol(), LEFT_ARROW);
    assert_eq!(row[icon + 2].fg, grey);
    assert_eq!(row[icon + 2].bg, chip);
    // The value: neutral text on the neutral area, upright, no icon in it.
    let value = position(&row, "1.52");
    assert_eq!(row[value].bg, grey);
    assert_eq!(row[value].fg, Color::Rgb(0xab, 0xb2, 0xbf));
    assert!(!row[value]
        .modifier
        .contains(ratatui::style::Modifier::ITALIC));
    assert!(
        !row_text(&row).contains("I  1.52"),
        "icon is not in the value"
    );
    // The second entry opens on the first value area, and its value takes
    // its own colour and italics.
    let second = position(&row, "J");
    assert_eq!(row[second - 2].symbol(), LEFT_ARROW);
    assert_eq!(row[second - 2].fg, Color::Rgb(0xd7, 0x87, 0x00));
    assert_eq!(row[second - 2].bg, grey);
    assert_eq!(row[second].bg, Color::Rgb(0xd7, 0x87, 0x00));
    let host = position(&row, "m4m");
    assert_eq!(row[host].fg, Color::Rgb(0x11, 0x22, 0x33));
    assert_eq!(row[host].bg, grey);
    assert!(row[host]
        .modifier
        .contains(ratatui::style::Modifier::ITALIC));
    assert!(!row[second]
        .modifier
        .contains(ratatui::style::Modifier::ITALIC));
    // The value area carries on past the text and the block ends on it.
    assert_eq!(row[host + 3].bg, grey);
    assert_eq!(row[host + 4].bg, grey);
}

#[test]
fn chip_look_entry_without_an_icon_is_only_the_value_area() {
    let row = top_row(
        chip_status(
            vec![segment("m4m")],
            vec![chip_entry(None, Some("#d78700"))],
        ),
        100,
    );
    let value = position(&row, "m4m");
    assert_eq!(row[value].bg, Color::Rgb(0x31, 0x35, 0x3f));
    assert!(
        !row.iter().any(|cell| cell.symbol() == LEFT_ARROW),
        "no chip, no arrows: {:?}",
        row_text(&row)
    );
    assert!(!row
        .iter()
        .any(|cell| cell.bg == Color::Rgb(0xd7, 0x87, 0x00)));
}

#[test]
fn chip_look_narrow_bar_drops_the_leftmost_entry_first() {
    let projected = chip_status(
        vec![segment("A  FIRST"), segment("B  SECOND")],
        vec![
            chip_entry(Some("A"), Some("#101010")),
            chip_entry(Some("B"), Some("#202020")),
        ],
    );
    let shown = |width: u16| {
        let text = row_text(&top_row(projected.clone(), width));
        (text.contains("FIRST"), text.contains("SECOND"))
    };
    assert_eq!(shown(120), (true, true));
    let widths: Vec<(u16, (bool, bool))> = (20..=120u16).rev().map(|w| (w, shown(w))).collect();
    let (_, only_last) = widths
        .iter()
        .find(|(_, state)| *state == (false, true))
        .expect("a width that keeps only the last entry");
    assert_eq!(*only_last, (false, true));
    assert!(
        widths.iter().all(|(_, state)| *state != (true, false)),
        "the rightmost stays longest"
    );
    assert_eq!(widths.last().unwrap().1, (false, false), "tabs win last");
}

#[test]
fn chip_look_without_readable_colours_falls_back_and_pill_look_is_unchanged() {
    // An unreadable value area colour leaves the bar background and the
    // theme's text colour; the entry colour still holds the chip.
    let mut projected = chip_status(
        vec![segment("I  1")],
        vec![chip_entry(Some("I"), Some("#61afef"))],
    );
    if let Some(look) = projected
        .resource_facts
        .as_mut()
        .and_then(|facts| facts.tab_bar_look.as_mut())
    {
        look.value_bg = Some("nonsense".into());
        look.value_fg = None;
    }
    let row = top_row(projected, 100);
    let icon = position(&row, "I");
    assert_eq!(row[icon].bg, Color::Rgb(0x61, 0xaf, 0xef));
    assert_ne!(row[position(&row, "1")].bg, Color::Rgb(0x31, 0x35, 0x3f));

    // Another look name, or none, is the pill look with the folded text.
    let mut other = chip_status(
        vec![segment("I  1")],
        vec![chip_entry(Some("I"), Some("#61afef"))],
    );
    if let Some(look) = other
        .resource_facts
        .as_mut()
        .and_then(|facts| facts.tab_bar_look.as_mut())
    {
        look.look = "future".into();
    }
    assert!(row_text(&top_row(other, 100)).contains(" I  1 "));
}

// The `notification` entry (fork issue 509): the client's visible notification
// as its own chip, at the slot the server named.

fn notification_event(kind: SemanticNotificationKind) -> ClientVisibleNotification {
    ClientVisibleNotification {
        endpoint_id: ClientEndpointId::Local,
        event: SemanticNotification {
            kind,
            title: "manager-lab finished".into(),
            body: Some("g-lab".into()),
            sound: None,
            agent: None,
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            position: None,
        },
        deadline: None,
    }
}

/// `load` then `notification` listed first: the slot is position 0.
fn notification_status(chip: bool) -> ClientShellSnapshot {
    let mut projected = if chip {
        chip_status(
            vec![segment("L  1.52")],
            vec![chip_entry(Some("L"), Some("#61afef"))],
        )
    } else {
        with_status(
            vec![segment("L 1.52")],
            " ",
            Some(vec![pill(None, Some("#112233"))]),
        )
    };
    if let Some(facts) = projected.resource_facts.as_mut() {
        facts.tab_bar_notification = Some(crate::protocol::ClientTabBarNotification {
            position: 0,
            style: ClientTabBarStyle::default(),
        });
    }
    projected
}

fn notification_state(
    projected: ClientShellSnapshot,
    notification: Option<ClientVisibleNotification>,
    in_tab_bar: bool,
) -> ClientShellState {
    let mut config = ClientShellConfig::from_config(&Config::default());
    config.mobile_width_threshold = 0;
    config.herdr_toast.in_tab_bar = in_tab_bar;
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state.visible_notification = notification;
    state
}

fn top_cells(state: &mut ClientShellState, width: u16) -> Vec<ratatui::buffer::Cell> {
    let frame = state.compose(width, 20).expect("frame");
    let buffer = frame.to_ratatui_buffer().expect("buffer");
    (0..width)
        .map(|x| buffer.cell((x, 0)).expect("cell").clone())
        .collect()
}

#[test]
fn notification_chip_sits_left_of_load_and_takes_the_kind_colour_in_the_pill_look() {
    let mut state = notification_state(
        notification_status(false),
        Some(notification_event(SemanticNotificationKind::NeedsAttention)),
        true,
    );
    let row = top_cells(&mut state, 140);
    let notice = position(&row, "manager-lab finished · g-lab");
    assert!(notice < position(&row, "L 1.52"), "left of the load");
    let red = state.config.palette.red;
    assert_eq!(row[notice].bg, red);

    let mut finished = notification_state(
        notification_status(false),
        Some(notification_event(SemanticNotificationKind::Finished)),
        true,
    );
    let row = top_cells(&mut finished, 140);
    assert_eq!(
        row[position(&row, "manager-lab")].bg,
        finished.config.palette.blue
    );
}

#[test]
fn notification_chip_holds_a_dot_on_the_kind_colour_in_the_chip_look() {
    let mut state = notification_state(
        notification_status(true),
        Some(notification_event(SemanticNotificationKind::NeedsAttention)),
        true,
    );
    let row = top_cells(&mut state, 140);
    let dot = position(&row, "●");
    assert_eq!(row[dot].bg, state.config.palette.red);
    let value = position(&row, "manager-lab finished · g-lab");
    assert_eq!(row[value].bg, Color::Rgb(0x31, 0x35, 0x3f));
    assert!(
        !row_text(&row).contains("●  manager"),
        "dot is not in the value"
    );
}

#[test]
fn notification_chip_takes_no_space_without_a_notification_or_a_slot() {
    let mut without = notification_state(notification_status(false), None, true);
    let row = top_cells(&mut without, 140);
    assert!(!row_text(&row).contains("manager"));
    assert!(without.hits.notification_chip.is_empty());
    let mut plain = notification_state(
        with_status(
            vec![segment("L 1.52")],
            " ",
            Some(vec![pill(None, Some("#112233"))]),
        ),
        Some(notification_event(SemanticNotificationKind::Finished)),
        true,
    );
    let row = top_cells(&mut plain, 140);
    assert!(!row_text(&row).contains("manager-lab finished · g-lab"));
    assert!(plain.hits.notification_chip.is_empty());
}

#[test]
fn in_tab_bar_swaps_the_floating_card_for_the_chip_and_the_chip_takes_the_click() {
    let finished = || notification_event(SemanticNotificationKind::Finished);
    let mut bar = notification_state(notification_status(false), Some(finished()), true);
    bar.compose(140, 20).unwrap();
    let chip = bar.hits.notification_chip;
    assert!(!chip.is_empty());
    assert_eq!(chip.y, 0);
    assert_eq!(
        bar.hits.notification_toast, chip,
        "the click is the toast's"
    );

    // Option off: both, and the card is a separate target below the tab row.
    let mut both = notification_state(notification_status(false), Some(finished()), false);
    both.compose(140, 20).unwrap();
    assert!(!both.hits.notification_chip.is_empty());
    assert_ne!(both.hits.notification_toast, both.hits.notification_chip);
    assert!(both.hits.notification_toast.y > 0);
}

#[test]
fn a_bar_too_narrow_for_the_chip_keeps_the_floating_card() {
    let mut state = notification_state(
        notification_status(false),
        Some(notification_event(SemanticNotificationKind::Finished)),
        true,
    );
    state.compose(40, 20).unwrap();
    assert!(state.hits.notification_chip.is_empty());
    assert!(!state.hits.notification_toast.is_empty());
    assert!(state.hits.notification_toast.y > 0);
}
