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

/// The pastel colour names, in palette order (the picker shows them in this
/// order), each with its fixed Catppuccin Mocha value. `grey` is overlay2: overlay0 is
/// the "dim" role and would make an icon read as disabled.
pub const PALETTE: &[(&str, (u8, u8, u8))] = &[
    ("rosewater", (0xf5, 0xe0, 0xdc)),
    ("flamingo", (0xf2, 0xcd, 0xcd)),
    ("pink", (0xf5, 0xc2, 0xe7)),
    ("mauve", (0xcb, 0xa6, 0xf7)),
    ("red", (0xf3, 0x8b, 0xa8)),
    ("maroon", (0xeb, 0xa0, 0xac)),
    ("peach", (0xfa, 0xb3, 0x87)),
    ("yellow", (0xf9, 0xe2, 0xaf)),
    ("green", (0xa6, 0xe3, 0xa1)),
    ("teal", (0x94, 0xe2, 0xd5)),
    ("sky", (0x89, 0xdc, 0xeb)),
    ("sapphire", (0x74, 0xc7, 0xec)),
    ("blue", (0x89, 0xb4, 0xfa)),
    ("lavender", (0xb4, 0xbe, 0xfe)),
    ("grey", (0x93, 0x99, 0xb2)),
];

/// The saturated colour names (fork issue 536), in picker order: Apple's
/// published system colours, "Default (dark)", from the Human Interface
/// Guidelines (<https://developer.apple.com/design/human-interface-guidelines/color>).
/// They are a second table because the short names already mean the pastels
/// above and are stored in sessions.
pub const VIVID_PALETTE: &[(&str, (u8, u8, u8))] = &[
    ("vivid-red", (0xff, 0x42, 0x45)),
    ("vivid-orange", (0xff, 0x92, 0x30)),
    ("vivid-yellow", (0xff, 0xd6, 0x00)),
    ("vivid-green", (0x30, 0xd1, 0x58)),
    ("vivid-mint", (0x00, 0xda, 0xc3)),
    ("vivid-teal", (0x00, 0xd2, 0xe0)),
    ("vivid-cyan", (0x3c, 0xd3, 0xfe)),
    ("vivid-blue", (0x00, 0x91, 0xff)),
    ("vivid-indigo", (0x6d, 0x7c, 0xff)),
    ("vivid-purple", (0xdb, 0x34, 0xf2)),
    ("vivid-pink", (0xff, 0x37, 0x5f)),
    ("vivid-brown", (0xb7, 0x8a, 0x66)),
    ("vivid-grey", (0x8e, 0x8e, 0x93)),
];

/// Other names for a colour, each with the name it stands for.
const ALIASES: &[(&str, &str)] = &[
    ("gray", "grey"),
    ("overlay", "grey"),
    ("vivid-gray", "vivid-grey"),
];

/// Every named colour: the pastels, then the saturated ones.
pub fn named_colors() -> impl Iterator<Item = &'static (&'static str, (u8, u8, u8))> {
    PALETTE.iter().chain(VIVID_PALETTE)
}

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
            "must be a palette name (rosewater, flamingo, pink, mauve, red, maroon, peach, yellow, \
             green, teal, sky, sapphire, blue, lavender, grey, vivid-red, vivid-orange, \
             vivid-yellow, vivid-green, vivid-mint, vivid-teal, vivid-cyan, vivid-blue, \
             vivid-indigo, vivid-purple, vivid-pink, vivid-brown, vivid-grey) or #rrggbb",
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
    named_colors()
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
        for (name, _) in PALETTE {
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
    fn vivid_names_are_accepted_and_pastels_keep_their_values() {
        assert_eq!(VIVID_PALETTE.len(), 13);
        for name in ["vivid-red", "Vivid-Gray", "VIVID-GREY", "vivid-mint"] {
            assert!(validate_color(name).is_ok(), "{name}");
        }
        assert_eq!(color_rgb("Vivid-Red"), Some((0xff, 0x42, 0x45)));
        assert_eq!(color_rgb("vivid-gray"), Some((0x8e, 0x8e, 0x93)));

        // The short names are stored in sessions: they stay the pastels.
        for (name, rgb) in [
            ("red", (0xf3, 0x8b, 0xa8)),
            ("yellow", (0xf9, 0xe2, 0xaf)),
            ("green", (0xa6, 0xe3, 0xa1)),
            ("teal", (0x94, 0xe2, 0xd5)),
            ("blue", (0x89, 0xb4, 0xfa)),
            ("pink", (0xf5, 0xc2, 0xe7)),
            ("grey", (0x93, 0x99, 0xb2)),
        ] {
            assert_eq!(color_rgb(name), Some(rgb), "{name}");
        }

        // A name and a value are each one swatch, and a refusal lists them all.
        let refusal = validate_color("vivid-plum").unwrap_err().to_string();
        let mut names = std::collections::HashSet::new();
        let mut values = std::collections::HashSet::new();
        for (name, rgb) in named_colors() {
            assert!(names.insert(*name), "{name} is listed twice");
            assert!(values.insert(*rgb), "{name}'s value is listed twice");
            assert!(refusal.contains(name), "{name} is not in {refusal:?}");
        }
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
