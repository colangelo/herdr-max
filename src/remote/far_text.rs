//! Text from another machine, made safe to print on this terminal.
//!
//! A far herdr, its server or the programs it runs can put terminal
//! controls in what they say: an OSC 52 that sets the clipboard, an OSC 0
//! that retitles the window, a CSI that moves the cursor over earlier
//! lines. A human-readable line built from far text shows each control as
//! a visible escape instead (`\x1b`, `\x7f`, `\u{9b}`), so it reaches the
//! terminal as plain characters. JSON output goes through `json_line`:
//! serde escapes the C0 controls already, but leaves DEL, the C1 controls
//! (U+009B is an 8-bit CSI) and the bidi marks raw.

use std::borrow::Cow;

/// `text` for one line: every C0 control but tab (newline and carriage
/// return included), DEL, every C1 control, and the bidirectional and line
/// separator marks that reorder or split what is shown, escaped visibly.
pub(crate) fn visible_line(text: &str) -> Cow<'_, str> {
    escape(text, false)
}

/// Far text of a core machine, for one line: `visible_line`, and a literal
/// backslash escaped too (`\\`), so far text cannot spell an escape that
/// this function would have written. Apply it once to a string, at the
/// point it is printed.
#[cfg(unix)]
pub(crate) fn far_line(text: &str) -> Cow<'_, str> {
    escape(text, true)
}

/// Far text of a core machine over several lines: each line as `far_line`,
/// real newlines kept.
#[cfg(unix)]
pub(crate) fn far_text(text: &str) -> String {
    text.split('\n')
        .map(|line| escape(line, true))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `value` as one line of JSON for a terminal: what serde writes, with every
/// character `visible_line` would hide written as a `\uXXXX` escape. The
/// result is the same JSON value. Such a character can only sit inside a
/// string, since every structural character is ASCII and not hidden.
pub(crate) fn json_line<T: serde::Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    Ok(escape_json(serde_json::to_string(value)?))
}

/// `json_line`, indented over several lines as `serde_json::to_string_pretty`.
pub(crate) fn json_pretty<T: serde::Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    Ok(escape_json(serde_json::to_string_pretty(value)?))
}

/// A raw newline in serde's output is always structural (serde escapes one inside a
/// string), so it stays: escaping it would put `\u000a` outside any string.
fn escape_json(text: String) -> String {
    let hidden = |ch: char| ch != '\n' && is_hidden(ch);
    if !text.chars().any(hidden) {
        return text;
    }
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if hidden(ch) {
            let mut units = [0u16; 2];
            for unit in ch.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn escape(text: &str, backslash: bool) -> Cow<'_, str> {
    let hidden = |ch: char| (ch != '\t' && is_hidden(ch)) || (backslash && ch == '\\');
    if !text.chars().any(hidden) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if !hidden(ch) {
            out.push(ch);
        } else if ch == '\\' {
            out.push_str("\\\\");
        } else if (ch as u32) < 0x80 {
            out.push_str(&format!("\\x{:02x}", ch as u32));
        } else {
            out.push_str(&format!("\\u{{{:x}}}", ch as u32));
        }
    }
    Cow::Owned(out)
}

/// C0, DEL and C1 (`char::is_control`), and the marks that reorder or
/// break a line on screen: the Arabic letter mark, the left-to-right and
/// right-to-left marks, the bidirectional embeddings, overrides and
/// isolates, and the line and paragraph separators.
pub(crate) fn is_hidden(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{61c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// security review 2026-11-23 M1: OSC 52, OSC 0 and CSI from a far side
    /// print as visible text, with no ESC, BEL or ST left.
    #[test]
    fn terminal_controls_print_as_visible_escapes() {
        let osc52 = "\x1b]52;c;aGVsbG8=\x07";
        let osc0 = "\x1b]0;pwned\x1b\\";
        let csi = "\x1b[2K\x1b[1A\r";
        let c1 = "\u{9b}31m\u{9d}0;t\u{9c}";
        let far = format!("a{osc52}b{osc0}c{csi}d{c1}\x7f\n\te");
        let line = visible_line(&far);
        assert_eq!(
            line,
            "a\\x1b]52;c;aGVsbG8=\\x07b\\x1b]0;pwned\\x1b\\c\\x1b[2K\\x1b[1A\\x0dd\\u{9b}31m\\u{9d}0;t\\u{9c}\\x7f\\x0a\te"
        );
        assert!(!line.chars().any(|ch| ch.is_control() && ch != '\t'));
        assert_eq!(visible_line("\u{202e}txt.exe"), "\\u{202e}txt.exe");
    }

    /// #310: the Arabic letter mark and the left/right marks print escaped.
    #[test]
    fn direction_marks_print_escaped() {
        assert_eq!(
            visible_line("a\u{61c}b\u{200e}c\u{200f}"),
            "a\\u{61c}b\\u{200e}c\\u{200f}"
        );
    }

    /// #310: a literal backslash in far text is escaped, so `\x1b` as text
    /// differs from an escaped ESC; and `far_text` keeps real newlines.
    #[cfg(unix)]
    #[test]
    fn far_line_escapes_its_backslashes_once() {
        assert_eq!(far_line("\\x1b"), "\\\\x1b");
        assert_ne!(far_line("\\x1b"), far_line("\x1b"));
        assert_eq!(far_line("\x1b"), "\\x1b");
        #[cfg(unix)]
        assert_eq!(far_text("a\\b\nc\r\nd\x1b"), "a\\\\b\nc\\x0d\nd\\x1b");
        assert_eq!(
            visible_line("C:\\dir"),
            "C:\\dir",
            "local text is unchanged"
        );
    }

    /// #315: serde leaves DEL, U+009B and U+202E raw; `json_line` writes
    /// them as `\u` escapes and the value is unchanged.
    #[test]
    fn json_lines_carry_no_raw_c1_bidi_or_del() {
        let far = "a\x1b]52;c;aGk=\x07b\u{9b}1Ac\u{202e}d\x7fe\nf\u{2028}g\u{85}";
        let value = serde_json::json!({ far: [far], "n": 1 });
        let line = json_line(&value).unwrap();
        assert!(!line.chars().any(is_hidden), "a control survived: {line:?}");
        assert!(line.contains("\\u009b") && line.contains("\\u202e") && line.contains("\\u007f"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap(),
            value
        );
        assert_eq!(
            json_line(&serde_json::json!({"a": "é漢"})).unwrap(),
            "{\"a\":\"é漢\"}"
        );
    }

    /// #406: pretty JSON keeps its structural newlines, so it parses back to the
    /// same value, while hidden characters inside strings are still escaped.
    #[test]
    fn pretty_json_keeps_its_line_breaks_and_parses_back() {
        let far = "a\u{9b}b\u{202e}c\x7fd\ne";
        let value = serde_json::json!({ "machines": [{ "name": far, "n": 1 }] });
        let pretty = json_pretty(&value).unwrap();
        assert!(pretty.contains('\n'), "line breaks kept: {pretty:?}");
        assert!(
            !pretty.contains("\\u000a"),
            "no escaped structural newline: {pretty:?}"
        );
        assert!(
            pretty.contains("\\u009b") && pretty.contains("\\u202e") && pretty.contains("\\u007f")
        );
        assert!(
            !pretty.chars().any(|ch| ch != '\n' && is_hidden(ch)),
            "a control survived: {pretty:?}"
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&pretty).unwrap(),
            value
        );
    }

    #[test]
    fn plain_text_is_borrowed_unchanged() {
        for plain in ["", "herdr 0.9.3 · ok", "tab\there", "é ü 漢字"] {
            assert!(matches!(visible_line(plain), Cow::Borrowed(text) if text == plain));
        }
    }
}
