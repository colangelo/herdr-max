//! A space's icon and colour (fork issue 528).
//!
//! Pure data and validation, shared by the server (which validates what the
//! API is given) and the client (which resolves the colour when it draws).
//! Nothing here touches the terminal, the filesystem or ratatui.

use std::fmt;

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// The longest glyph accepted, in bytes. A ZWJ emoji sequence is about 25.
const MAX_GLYPH_BYTES: usize = 32;

/// A space's optional glyph and colour. A `Workspace` never holds one with
/// both parts `None`: that is stored as no appearance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceAppearance {
    /// One grapheme, 1 or 2 cells wide (`validate_glyph`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    /// A palette name or `#rrggbb`, as the user gave it (`validate_color`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl SpaceAppearance {
    pub fn is_empty(&self) -> bool {
        self.glyph.is_none() && self.color.is_none()
    }

    /// `None` for an appearance with neither part.
    pub fn normalized(self) -> Option<Self> {
        (!self.is_empty()).then_some(self)
    }
}

/// Why a glyph or a colour was refused. The variant names the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceError {
    Glyph(&'static str),
    Color(&'static str),
}

impl fmt::Display for AppearanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Glyph(reason) => write!(f, "glyph: {reason}"),
            Self::Color(reason) => write!(f, "color: {reason}"),
        }
    }
}

impl std::error::Error for AppearanceError {}

/// A colour name and its fixed value, which no theme changes.
type NamedColor = (&'static str, (u8, u8, u8));

/// The one list of colours for spaces, their agents and superspaces, in picker
/// order: rows of `COLORS_PER_ROW`, first light, then strong, then dark, each
/// from red round to pink, so a column is one hue (fork issue 646).
///
/// Any two differ by at least 10 in CIEDE2000, which is what an icon of one cell
/// needs. Most of the light ones are Catppuccin Mocha accents (`grey` is
/// overlay2: overlay0 is the "dim" role and would make an icon read as
/// disabled). The older strong ones are Apple's system colours, "Default (dark)".
/// Sessions keep the names, so a name never gets another value.
pub const COLORS: &[NamedColor] = &[
    ("red", (0xf3, 0x8b, 0xa8)),
    ("peach", (0xfa, 0xb3, 0x87)),
    ("yellow", (0xf9, 0xe2, 0xaf)),
    ("lime", (0xd0, 0xdb, 0x69)),
    ("green", (0xa6, 0xe3, 0xa1)),
    ("teal", (0x94, 0xe2, 0xd5)),
    ("sky", (0x89, 0xdc, 0xeb)),
    ("blue", (0x89, 0xb4, 0xfa)),
    ("mauve", (0xcb, 0xa6, 0xf7)),
    ("pink", (0xf5, 0xc2, 0xe7)),
    ("rosewater", (0xf5, 0xe0, 0xdc)),
    ("vivid-red", (0xff, 0x42, 0x45)),
    ("vivid-orange", (0xff, 0x92, 0x30)),
    ("vivid-yellow", (0xff, 0xd6, 0x00)),
    ("vivid-lime", (0x94, 0xff, 0x28)),
    ("vivid-green", (0x30, 0xd1, 0x58)),
    ("jade", (0x23, 0xa9, 0x8b)),
    ("cyan", (0x03, 0x9c, 0xc1)),
    ("vivid-blue", (0x00, 0x91, 0xff)),
    ("indigo", (0x81, 0x56, 0xfa)),
    ("vivid-purple", (0xdb, 0x34, 0xf2)),
    ("magenta", (0xf0, 0x13, 0x86)),
    ("brick", (0xb8, 0x4a, 0x45)),
    ("rust", (0xad, 0x61, 0x01)),
    ("vivid-brown", (0xb7, 0x8a, 0x66)),
    ("olive", (0x8b, 0x7b, 0x02)),
    ("forest", (0x50, 0x8f, 0x42)),
    ("petrol", (0x29, 0x81, 0x7f)),
    ("grey", (0x93, 0x99, 0xb2)),
    ("steel", (0x53, 0x76, 0xa8)),
    ("plum", (0x94, 0x72, 0xac)),
    ("wine", (0xaa, 0x65, 0x78)),
];

/// Colours in a row of the picker.
pub const COLORS_PER_ROW: usize = 11;

/// Names that spaces have from before `COLORS`. They still draw, and the picker
/// does not offer them: each is too close to one of the list.
const OLDER_COLORS: &[NamedColor] = &[
    ("flamingo", (0xf2, 0xcd, 0xcd)),
    ("maroon", (0xeb, 0xa0, 0xac)),
    ("sapphire", (0x74, 0xc7, 0xec)),
    ("lavender", (0xb4, 0xbe, 0xfe)),
    ("vivid-mint", (0x00, 0xda, 0xc3)),
    ("vivid-teal", (0x00, 0xd2, 0xe0)),
    ("vivid-cyan", (0x3c, 0xd3, 0xfe)),
    ("vivid-indigo", (0x6d, 0x7c, 0xff)),
    ("vivid-pink", (0xff, 0x37, 0x5f)),
    ("vivid-grey", (0x8e, 0x8e, 0x93)),
];

/// Other names for a colour, each with the name it stands for.
const ALIASES: &[(&str, &str)] = &[
    ("gray", "grey"),
    ("overlay", "grey"),
    ("brown", "vivid-brown"),
    ("vivid-gray", "vivid-grey"),
];

/// Check a glyph: after trimming, exactly one grapheme cluster, 1 or 2 cells
/// wide, with no control or whitespace character, at most 32 bytes.
pub fn validate_glyph(glyph: &str) -> Result<(), AppearanceError> {
    let glyph = glyph.trim();
    if glyph.is_empty() {
        return Err(AppearanceError::Glyph("is empty"));
    }
    if glyph.len() > MAX_GLYPH_BYTES {
        return Err(AppearanceError::Glyph("is longer than 32 bytes"));
    }
    if glyph
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(AppearanceError::Glyph(
            "has a control or whitespace character",
        ));
    }
    if glyph.graphemes(true).nth(1).is_some() {
        return Err(AppearanceError::Glyph("must be a single character"));
    }
    if !(1..=2).contains(&glyph.width()) {
        return Err(AppearanceError::Glyph("must be 1 or 2 cells wide"));
    }
    Ok(())
}

/// Check a colour: a palette name (any case) or `#` and 6 hex digits.
pub fn validate_color(color: &str) -> Result<(), AppearanceError> {
    if color_rgb(color).is_some() {
        Ok(())
    } else {
        Err(AppearanceError::Color(
            "must be a palette name (red, peach, yellow, lime, green, teal, sky, blue, mauve, \
             pink, rosewater, vivid-red, vivid-orange, vivid-yellow, vivid-lime, vivid-green, \
             jade, cyan, vivid-blue, indigo, vivid-purple, magenta, brick, rust, vivid-brown, \
             olive, forest, petrol, grey, steel, plum, wine) or #rrggbb",
        ))
    }
}

/// The colour a name or hex value draws in; `None` for a name this build does
/// not know, so a value written by a newer build draws in the default colour.
pub fn color_rgb(color: &str) -> Option<(u8, u8, u8)> {
    let color = color.trim();
    if let Some(hex) = color.strip_prefix('#') {
        return parse_hex(hex);
    }
    let name = ALIASES
        .iter()
        .find(|(alias, _)| alias.eq_ignore_ascii_case(color))
        .map_or(color, |(_, name)| name);
    COLORS
        .iter()
        .chain(OLDER_COLORS)
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|(_, rgb)| *rgb)
}

fn parse_hex(hex: &str) -> Option<(u8, u8, u8)> {
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    Some((channel(0)?, channel(2)?, channel(4)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_accepts_names_hex_and_one_glyph() {
        for (name, _) in COLORS.iter().chain(OLDER_COLORS) {
            assert!(validate_color(name).is_ok(), "{name}");
            assert!(validate_color(&name.to_uppercase()).is_ok(), "{name}");
        }
        for alias in [
            "gray", "Gray", "overlay", "OVERLAY", "Mauve", "#CBA6F7", "#0a0B0c",
        ] {
            assert!(validate_color(alias).is_ok(), "{alias}");
        }
        assert_eq!(color_rgb("Mauve"), Some((0xcb, 0xa6, 0xf7)));
        assert_eq!(color_rgb("#CBA6F7"), Some((0xcb, 0xa6, 0xf7)));
        assert_eq!(color_rgb("teal"), Some((0x94, 0xe2, 0xd5)));
        assert_eq!(color_rgb("gray"), color_rgb("grey"));
        assert_eq!(color_rgb("overlay"), Some((0x93, 0x99, 0xb2)));

        // A 1-cell Nerd Font icon, a 2-cell emoji and a ZWJ emoji sequence.
        for glyph in ["\u{f489}", "🚀", "👩\u{200d}💻", " 🚀 "] {
            assert!(validate_glyph(glyph).is_ok(), "{glyph:?}");
        }

        // The colour text is kept as given: the type stores it, nothing
        // rewrites the case.
        let appearance = SpaceAppearance {
            glyph: Some("\u{f489}".into()),
            color: Some("Mauve".into()),
        };
        let json = serde_json::to_value(&appearance).unwrap();
        assert_eq!(json["color"], "Mauve");
        let back: SpaceAppearance = serde_json::from_value(json).unwrap();
        assert_eq!(back, appearance);
        assert_eq!(SpaceAppearance::default().normalized(), None);
    }

    #[test]
    fn a_name_from_before_the_one_list_keeps_its_value() {
        for (name, rgb) in [
            ("red", (0xf3, 0x8b, 0xa8)),
            ("maroon", (0xeb, 0xa0, 0xac)),
            ("yellow", (0xf9, 0xe2, 0xaf)),
            ("teal", (0x94, 0xe2, 0xd5)),
            ("sapphire", (0x74, 0xc7, 0xec)),
            ("lavender", (0xb4, 0xbe, 0xfe)),
            ("grey", (0x93, 0x99, 0xb2)),
            ("Vivid-Red", (0xff, 0x42, 0x45)),
            ("vivid-pink", (0xff, 0x37, 0x5f)),
            ("vivid-teal", (0x00, 0xd2, 0xe0)),
            ("vivid-gray", (0x8e, 0x8e, 0x93)),
            ("vivid-brown", (0xb7, 0x8a, 0x66)),
        ] {
            assert_eq!(color_rgb(name), Some(rgb), "{name}");
        }
        assert_eq!(color_rgb("brown"), color_rgb("vivid-brown"));
    }

    #[test]
    fn each_colour_of_the_list_is_there_once_and_named_in_a_refusal() {
        let refusal = validate_color("vivid-plum").unwrap_err().to_string();
        let mut names = std::collections::HashSet::new();
        for (name, _) in COLORS.iter().chain(OLDER_COLORS) {
            assert!(names.insert(*name), "{name} is listed twice");
        }
        for (name, _) in COLORS {
            assert!(refusal.contains(name), "{name} is not in {refusal:?}");
        }
    }

    #[test]
    fn no_two_colours_of_the_list_look_alike() {
        for (at, (name, rgb)) in COLORS.iter().enumerate() {
            for (other, other_rgb) in &COLORS[at + 1..] {
                let distance = ciede2000(*rgb, *other_rgb);
                assert!(distance >= 10.0, "{name} and {other}: {distance:.1}");
            }
        }
        // The measure itself: a pair that the list no longer has together.
        let old = ciede2000((0xf3, 0x8b, 0xa8), (0xeb, 0xa0, 0xac));
        assert!((6.0..6.6).contains(&old), "{old}");
    }

    /// How different two colours look; 0 is the same.
    fn ciede2000(one: (u8, u8, u8), two: (u8, u8, u8)) -> f64 {
        let (l1, a1, b1) = lab(one);
        let (l2, a2, b2) = lab(two);
        let pull = |chroma: f64| (chroma.powi(7) / (chroma.powi(7) + 25f64.powi(7))).sqrt();
        let g = 1.5 - 0.5 * pull((a1.hypot(b1) + a2.hypot(b2)) / 2.0);
        let (a1, a2) = (a1 * g, a2 * g);
        let (c1, c2) = (a1.hypot(b1), a2.hypot(b2));
        let (h1, h2) = (
            b1.atan2(a1).to_degrees().rem_euclid(360.0),
            b2.atan2(a2).to_degrees().rem_euclid(360.0),
        );
        let turn = (h2 - h1 + 540.0).rem_euclid(360.0) - 180.0;
        let hue = (h1 + turn / 2.0).rem_euclid(360.0);
        let (l, c) = ((l1 + l2) / 2.0, (c1 + c2) / 2.0);
        let cos = |degrees: f64| degrees.to_radians().cos();
        let t = 1.0 - 0.17 * cos(hue - 30.0) + 0.24 * cos(2.0 * hue) + 0.32 * cos(3.0 * hue + 6.0)
            - 0.20 * cos(4.0 * hue - 63.0);
        let light = (l - 50.0).powi(2);
        let dl = (l2 - l1) / (1.0 + 0.015 * light / (20.0 + light).sqrt());
        let dc = (c2 - c1) / (1.0 + 0.045 * c);
        let dh = 2.0 * (c1 * c2).sqrt() * (turn / 2.0).to_radians().sin() / (1.0 + 0.015 * c * t);
        let bend = 60.0 * (-((hue - 275.0) / 25.0).powi(2)).exp();
        let rotation = -2.0 * pull(c) * bend.to_radians().sin();
        (dl * dl + dc * dc + dh * dh + rotation * dc * dh).sqrt()
    }

    fn lab((red, green, blue): (u8, u8, u8)) -> (f64, f64, f64) {
        let linear = |channel: u8| {
            let channel = f64::from(channel) / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (linear(red), linear(green), linear(blue));
        let f = |t: f64| {
            if t > 0.008856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        };
        let x = f((0.412_456 * r + 0.357_576 * g + 0.180_438 * b) / 0.950_47);
        let y = f(0.212_673 * r + 0.715_152 * g + 0.072_175 * b);
        let z = f((0.019_334 * r + 0.119_192 * g + 0.950_304 * b) / 1.088_83);
        (116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z))
    }

    #[test]
    fn appearance_rejects_bad_glyphs_and_colours() {
        let long_cluster = format!("e{}", "\u{301}".repeat(16));
        assert_eq!(long_cluster.len(), 33);
        assert_eq!(long_cluster.graphemes(true).count(), 1);
        for glyph in [
            "ab",
            "",
            "   ",
            "\t",
            "\u{7}",
            "🚀🚀",
            long_cluster.as_str(),
        ] {
            assert!(
                matches!(validate_glyph(glyph), Err(AppearanceError::Glyph(_))),
                "{glyph:?} must be refused as a glyph"
            );
        }
        for color in ["purple", "#12345", "cba6f7", "#gggggg", "", "#cba6f7ff"] {
            let error = validate_color(color).unwrap_err();
            assert!(matches!(error, AppearanceError::Color(_)), "{color:?}");
            assert!(error.to_string().starts_with("color: "));
        }
        assert!(validate_glyph("ab")
            .unwrap_err()
            .to_string()
            .starts_with("glyph: "));
        assert_eq!(color_rgb("purple"), None);
    }
}
