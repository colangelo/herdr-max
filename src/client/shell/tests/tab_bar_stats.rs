//! Styled `tab_bar_right` pills with Powerline arrows (fork issue 502).
use super::*;
use crate::protocol::{ClientShellResourceFacts, ClientShellTabStatusSegment, ClientTabBarStyle};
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
