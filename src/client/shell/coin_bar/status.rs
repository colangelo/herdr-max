//! The status entries of the coin bar: one sleeve of values that ends in the
//! host's coin, on ten levels from everything to nothing (design D3, D6).
use super::*;

/// 0 everything, 1 no year, 2 no memory total, 3 one load, 4 no uptime, 5 no
/// date, 6 bare digits, 7 clock and host, 8 host, 9 nothing.
pub(super) const LEVELS: usize = 10;

const ONE_LOAD: usize = 3;
const NO_UPTIME: usize = 4;
const NO_DATE: usize = 5;
const CLOCK: usize = 7;

/// A little more than any uptime under 100 days, so the hour does not move a
/// thing.
const UPTIME_WIDTH: u16 = 11;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Load,
    Cpu,
    Memory,
    Uptime,
    Datetime,
    Hostname,
    /// Text, a command, or a kind this build does not know.
    Other,
}

struct Entry {
    kind: Kind,
    icon: Option<String>,
    value: String,
    /// The entry's own colour: its icon, and its digits without one.
    hue: Color,
    value_fg: Color,
    italic: bool,
    /// The endpoint's emphasis, as for `ZOOM`.
    accent: bool,
}

pub(super) struct StatusEntries {
    entries: Vec<Entry>,
    host: Option<Entry>,
}

/// Between two loads and between two kinds of core, on every level.
const BETWEEN: &str = " │ ";

/// The parts of `1.52 │ 1.80 │ 1.95`.
fn figures(value: &str) -> impl Iterator<Item = &str> {
    value.split('│').map(str::trim)
}

/// `26/12/2026` without its year: the part of four digits goes.
fn without_year(date: &str) -> String {
    let Some(separator) = date.chars().find(|c| matches!(c, '/' | '-' | '.')) else {
        return date.to_owned();
    };
    date.split(separator)
        .filter(|part| part.len() != 4 || !part.bytes().all(|byte| byte.is_ascii_digit()))
        .collect::<Vec<_>>()
        .join(&separator.to_string())
}

/// A date and time on `level`: whole, without the year, the time alone.
fn datetime(value: &str, level: usize) -> String {
    if level == 0 {
        return value.to_owned();
    }
    let words = value.split_whitespace();
    let time = words.clone().filter(|word| word.contains(':'));
    if level >= NO_DATE && time.clone().next().is_some() {
        return time.collect::<Vec<_>>().join(" ");
    }
    words.map(without_year).collect::<Vec<_>>().join(" ")
}

/// The icon at the start of `text`, two blanks before the value. The person
/// writes the text of a date or a command, which can hold two blanks of its
/// own ("Dec  5"), so there words are never an icon.
fn split_icon(text: &str, kind: Kind) -> (Option<&str>, &str) {
    match text.split_once("  ") {
        Some((icon, value))
            if !matches!(kind, Kind::Datetime | Kind::Other)
                || !icon.contains(char::is_alphanumeric) =>
        {
            (Some(icon), value)
        }
        _ => (None, text),
    }
}

impl Entry {
    /// The value on `level`, padded to its usual widest so that the bar does
    /// not move with a digit; `None` when the level leaves the entry out.
    fn value(&self, level: usize) -> Option<String> {
        let digits = level >= DIGITS;
        if level >= CLOCK && self.kind != Kind::Datetime || level > CLOCK {
            return None;
        }
        Some(match self.kind {
            Kind::Load => {
                let shown = if level >= ONE_LOAD { 1 } else { usize::MAX };
                figures(&self.value)
                    .take(shown)
                    .map(|figure| format!("{figure:>5}"))
                    .collect::<Vec<_>>()
                    .join(BETWEEN)
            }
            Kind::Cpu => figures(&self.value)
                .map(|figure| match figure.split_once(' ') {
                    Some((_, percent)) if digits => format!("{percent:>4}"),
                    Some((core, percent)) => format!("{core}{percent:>4}"),
                    None => format!("{figure:>4}"),
                })
                .collect::<Vec<_>>()
                .join(BETWEEN),
            Kind::Memory => {
                let mut figures = figures(&self.value);
                let used = format!("{:>5}", figures.next().unwrap_or_default());
                match figures.next() {
                    Some(total) if level < 2 => format!("{used} / {total}"),
                    _ => used,
                }
            }
            Kind::Uptime if level >= NO_UPTIME => return None,
            Kind::Datetime => datetime(&self.value, level),
            Kind::Other if digits => return None,
            Kind::Uptime | Kind::Hostname | Kind::Other => self.value.clone(),
        })
    }
}

impl Entry {
    /// `value` cut at what stands between its figures, which is drawn in the
    /// entry's own colour: each part and whether it is a separator.
    fn runs<'v>(&self, value: &'v str) -> Vec<(&'v str, bool)> {
        let separator = match self.kind {
            Kind::Load | Kind::Cpu => '│',
            Kind::Memory => '/',
            Kind::Uptime => '·',
            Kind::Datetime | Kind::Hostname | Kind::Other => return vec![(value, false)],
        };
        value
            .split_inclusive(separator)
            .flat_map(|part| match part.strip_suffix(separator) {
                Some(figure) => vec![(figure, false), (&part[figure.len()..], true)],
                None => vec![(part, false)],
            })
            .filter(|(text, _)| !text.is_empty())
            .collect()
    }
}

impl StatusEntries {
    pub(super) fn new(snapshot: &ClientShellSnapshot, palette: &Palette) -> Self {
        let facts = snapshot.resource_facts.as_ref();
        let parse =
            |value: &Option<String>| value.as_deref().and_then(crate::config::try_parse_color);
        let plain = facts
            .and_then(|facts| facts.tab_bar_look.as_ref())
            .and_then(|look| parse(&look.value_fg))
            .unwrap_or(palette.subtext0);
        let styles = facts
            .and_then(|facts| facts.tab_bar_styles.as_ref())
            .filter(|styles| styles.len() == snapshot.tab_bar_right.len());
        let mut host = None;
        let mut entries = Vec::new();
        for (index, segment) in snapshot.tab_bar_right.iter().enumerate() {
            let style = styles.map(|styles| &styles[index]);
            let kind = match style.and_then(|style| style.kind.as_deref()) {
                Some("load") => Kind::Load,
                Some("cpu") => Kind::Cpu,
                Some("memory") => Kind::Memory,
                Some("uptime") => Kind::Uptime,
                Some("datetime") => Kind::Datetime,
                Some("hostname") => Kind::Hostname,
                _ => Kind::Other,
            };
            // The endpoint sends the icon apart for its chip look only; the
            // text always starts with it, two blanks before the value.
            let (icon, value) = match style.and_then(|style| style.icon.as_deref()) {
                Some(icon) => (
                    Some(icon),
                    segment.text.strip_prefix(icon).unwrap_or(&segment.text),
                ),
                None if style.is_some_and(|style| style.kind.is_some()) => {
                    split_icon(&segment.text, kind)
                }
                None => (None, segment.text.as_str()),
            };
            let (icon, value) = (icon.map(str::to_owned), value.trim().to_owned());
            let own = style.and_then(|style| parse(&style.bg).or_else(|| parse(&style.fg)));
            let entry = Entry {
                kind,
                icon,
                value,
                hue: own.unwrap_or(palette.overlay1),
                value_fg: style
                    .and_then(|style| parse(&style.value_fg))
                    .unwrap_or(plain),
                italic: style.is_some_and(|style| style.italic),
                accent: segment.accent,
            };
            if entry.kind == Kind::Hostname {
                host = Some(entry);
            } else {
                entries.push(entry);
            }
        }
        Self { entries, host }
    }

    /// The entries on `level`, from one round end to the other, and a blank; empty
    /// when the level shows none.
    pub(super) fn pieces(&self, level: usize, paint: &Paint<'_>) -> Vec<Span<'static>> {
        let (bar, sleeve) = (paint.bar, paint.sleeve);
        let digits = level >= DIGITS;
        let mut body = Vec::new();
        for entry in &self.entries {
            let Some(value) = entry.value(level) else {
                continue;
            };
            let before = if body.is_empty() { "" } else { "  " };
            let icon = entry.icon.as_deref().filter(|_| !digits);
            let fg = if entry.accent {
                paint.palette.accent
            } else if digits {
                entry.hue
            } else {
                entry.value_fg
            };
            body.push(piece(
                match icon {
                    Some(icon) => format!("{before}{icon}  "),
                    None => before.to_owned(),
                },
                entry.hue,
                sleeve,
            ));
            for (text, between) in entry.runs(&value) {
                let mut run = piece(text, if between { entry.hue } else { fg }, sleeve);
                if entry.italic {
                    run = italic(run);
                }
                if entry.accent {
                    run = bold(run);
                }
                body.push(run);
            }
        }
        let host = self.host.as_ref().filter(|_| level + 1 < LEVELS);
        let mut pieces = Vec::new();
        let mut behind = bar;
        if !body.is_empty() {
            pieces.push(piece(LEFT, sleeve, bar));
            pieces.append(&mut body);
            if host.is_some() {
                pieces.push(piece(" ", sleeve, sleeve));
                behind = sleeve;
            } else {
                pieces.push(piece(RIGHT, sleeve, bar));
            }
        }
        if let Some(host) = host {
            let fill = over(host.hue, bar, 26);
            let icon = host.icon.as_deref().filter(|_| !digits);
            let text = match icon {
                Some(icon) => format!("{icon}  {}", host.value),
                None => host.value.clone(),
            };
            pieces.push(piece(LEFT, fill, behind));
            pieces.push(bold(piece(text, host.hue, fill)));
            pieces.push(piece(RIGHT, fill, bar));
        }
        // Ghostty paints the window's edge in the colour of a round end that
        // is in the last column, so the bar's own blank ends the row.
        if !pieces.is_empty() {
            pieces.push(piece(" ", bar, bar));
        }
        pieces
    }

    /// The width of every level, with room for a longer uptime.
    pub(super) fn widths(&self, paint: &Paint<'_>) -> [u16; LEVELS] {
        let spare = self
            .entries
            .iter()
            .filter(|entry| entry.kind == Kind::Uptime)
            .map(|entry| UPTIME_WIDTH.saturating_sub(display_width(&entry.value)))
            .sum::<u16>();
        std::array::from_fn(|level| {
            width(&self.pieces(level, paint)) + if level < NO_UPTIME { spare } else { 0 }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: Kind, value: &str) -> Entry {
        Entry {
            kind,
            icon: None,
            value: value.into(),
            hue: Color::Red,
            value_fg: Color::Gray,
            italic: false,
            accent: false,
        }
    }

    #[test]
    fn a_value_loses_its_detail_level_by_level() {
        for (kind, value, levels) in [
            (
                Kind::Load,
                "14.88 │ 19.78 │ 20.31",
                [
                    (0, Some("14.88 │ 19.78 │ 20.31")),
                    (3, Some("14.88")),
                    (7, None),
                ],
            ),
            (
                Kind::Cpu,
                "P 79% │ E 6%",
                [
                    (0, Some("P 79% │ E  6%")),
                    (6, Some(" 79% │   6%")),
                    (7, None),
                ],
            ),
            (
                Kind::Memory,
                "9.6G │ 64G",
                [(1, Some(" 9.6G / 64G")), (2, Some(" 9.6G")), (7, None)],
            ),
            (
                Kind::Uptime,
                "2d·17h·8m",
                [(3, Some("2d·17h·8m")), (4, None), (6, None)],
            ),
            (
                Kind::Datetime,
                "26/12/2026 13:46",
                [
                    (0, Some("26/12/2026 13:46")),
                    (1, Some("26/12 13:46")),
                    (7, Some("13:46")),
                ],
            ),
            (
                Kind::Other,
                "prod",
                [(0, Some("prod")), (5, Some("prod")), (6, None)],
            ),
        ] {
            let entry = entry(kind, value);
            for (level, expected) in levels {
                assert_eq!(entry.value(level).as_deref(), expected, "{kind:?} {level}");
            }
        }
    }

    #[test]
    fn what_stands_between_two_figures_is_apart() {
        for (kind, value, expected) in [
            (
                Kind::Load,
                "1.5 │ 1.8",
                vec![("1.5 ", false), ("│", true), (" 1.8", false)],
            ),
            (
                Kind::Memory,
                "9G / 64G",
                vec![("9G ", false), ("/", true), (" 64G", false)],
            ),
            (
                Kind::Uptime,
                "2d·8m",
                vec![("2d", false), ("·", true), ("8m", false)],
            ),
            (Kind::Datetime, "26/12 13:46", vec![("26/12 13:46", false)]),
        ] {
            assert_eq!(entry(kind, value).runs(value), expected);
        }
    }

    #[test]
    fn two_blanks_inside_a_value_do_not_make_an_icon() {
        for (kind, text, expected) in [
            (
                Kind::Datetime,
                "\u{f00f0}  26/12 13:46",
                (Some("\u{f00f0}"), "26/12 13:46"),
            ),
            (Kind::Datetime, "Dec  5 13:46", (None, "Dec  5 13:46")),
            (Kind::Other, "a  b", (None, "a  b")),
            (Kind::Cpu, "CPU  P 79%", (Some("CPU"), "P 79%")),
        ] {
            assert_eq!(split_icon(text, kind), expected);
        }
    }

    #[test]
    fn dates_of_other_shapes_lose_only_a_year() {
        assert_eq!(datetime("2026-12-26 13:46", 1), "12-26 13:46");
        assert_eq!(datetime("Sat 26 Dec 13:46", 1), "Sat 26 Dec 13:46");
        assert_eq!(datetime("26/12/2026", 5), "26/12", "a date alone stays");
    }
}
