//! The light that runs over the name of a busy space (fork issue 540).

use super::sidebar_overflow::lift;
use ratatui::style::{Color, Style};
use ratatui::text::Span;
use unicode_segmentation::UnicodeSegmentation;

/// How far a cell goes toward the light's colour, in percent, by its distance
/// from the middle of the light.
const GLOW: [u32; 3] = [100, 58, 16];

/// Ticks the name rests between two runs.
const PAUSE: usize = 4;

/// The light's colour for a theme with this text colour: white, or the text itself when that is dark,
/// because white letters vanish on the light background of such a theme (fork issue 600).
pub(super) fn light_for(text: Color) -> Color {
    match text {
        Color::Rgb(r, g, b) if u32::from(r) + u32::from(g) + u32::from(b) < 384 => text,
        _ => Color::Rgb(255, 255, 255),
    }
}

/// `name` with the light at `frame`: it moves one cell per tick from the first
/// cell to the last, then rests. A base colour that is not RGB stays as it is.
pub(super) fn lit_name(name: &str, base: Style, frame: u8, light: Color) -> Vec<Span<'static>> {
    let width = usize::from(super::render::display_width(name));
    let middle = usize::from(frame) % (width + PAUSE);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cell = 0_usize;
    for grapheme in name.graphemes(true) {
        let glow = GLOW.get(cell.abs_diff(middle)).copied();
        let style = glow
            .zip(base.fg)
            .and_then(|(percent, fg)| lift(fg, light, percent))
            .map_or(base, |fg| base.fg(fg));
        match spans.last_mut() {
            Some(last) if last.style == style => last.content.to_mut().push_str(grapheme),
            _ => spans.push(Span::styled(grapheme.to_owned(), style)),
        }
        cell += usize::from(super::render::display_width(grapheme));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    const PINK: Color = Color::Rgb(255, 55, 95);
    const WHITE: Color = Color::Rgb(255, 255, 255);

    /// The colour of each grapheme at `frame`.
    fn colours(name: &str, frame: u8) -> Vec<Color> {
        let spans = lit_name(name, Style::default().fg(PINK), frame, WHITE);
        assert_eq!(
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            name
        );
        spans
            .iter()
            .flat_map(|span| {
                std::iter::repeat_n(
                    span.style.fg.expect("colour"),
                    span.content.graphemes(true).count(),
                )
            })
            .collect()
    }

    #[test]
    fn the_light_is_dark_where_the_text_is_dark() {
        let latte_text = Color::Rgb(76, 79, 105);
        assert_eq!(light_for(latte_text), latte_text);
        assert_eq!(light_for(Color::Rgb(205, 214, 244)), WHITE);
        assert_eq!(light_for(Color::Reset), WHITE);
    }

    #[test]
    fn the_light_moves_a_cell_per_tick_and_rests_after_the_last() {
        let lit = |frame| colours("herdr", frame).iter().position(|c| *c == WHITE);
        assert_eq!(
            (0..10).map(lit).collect::<Vec<_>>(),
            [
                Some(0),
                Some(1),
                Some(2),
                Some(3),
                Some(4),
                None,
                None,
                None,
                None,
                Some(0)
            ]
        );
        assert_eq!(
            colours("herdr", 8),
            [PINK; 5],
            "dark at the end of the rest"
        );
    }

    #[test]
    fn wide_letters_count_two_cells_and_clusters_stay_whole() {
        // Cells: 界 0-1, e with its accent 2, x 3.
        let name = "界e\u{301}x";
        assert_eq!(colours(name, 0)[0], WHITE);
        assert_eq!(colours(name, 2)[1], WHITE);
        assert_eq!(colours(name, 3)[2], WHITE);
        assert!(lit_name("", Style::default(), 3, WHITE).is_empty());
        // A name cut by a narrow row: the mark is the last cell.
        let cut = crate::ui::text::truncate_end("direction", 5);
        assert_eq!(cut, "dire…");
        assert_eq!(colours(&cut, 4)[4], WHITE);
        assert_eq!(colours(&cut, 8), [PINK; 5]);
    }

    #[test]
    fn a_named_terminal_colour_stays_as_it_is() {
        let base = Style::default().fg(Color::Blue);
        assert_eq!(
            lit_name("herdr", base, 2, WHITE),
            [Span::styled("herdr".to_owned(), base)]
        );
    }
}
