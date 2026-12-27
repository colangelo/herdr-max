//! Where a turn starts on an agent's own screen, for the scroll to the last
//! answer (fork issue 325,
//! fork issue 325).
//!
//! A manifest's optional `[answer_anchor]` table says how a submitted prompt
//! and the first line of an answer look, which rows the app pins at its top
//! while scrolled, and which key takes it to its bottom. This module only
//! reads screens; the scrolling lives in `server::answer_scroll`.

use regex::Regex;
use serde::Deserialize;

use crate::api::schema::PaneApplicationScrollIntent;

const MAX_ANCHOR_REGEXES: usize = 8;
const MAX_ANCHOR_REGEX_CHARS: usize = 512;
const MAX_PINNED_TOP_ROWS: usize = 8;

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct ManifestAnswerAnchor {
    /// The rows that scroll: `above_prompt_box` (the screen above the input
    /// box's two rules) or `whole_recent`. Both start at row 0, so row
    /// numbers stay screen rows.
    #[serde(default = "default_anchor_region")]
    region: String,
    /// A submitted prompt's first row matches one of these.
    prompt_line_regex: Vec<String>,
    /// An answer block's first row matches one of these.
    answer_line_regex: Vec<String>,
    /// Rows the app draws over the top of the scrolled transcript (Claude
    /// Code pins the current turn's prompt there). They are never taken as
    /// a prompt, and the answer belongs right under them.
    #[serde(default)]
    pinned_top_rows: usize,
    /// The key that takes the app to its bottom.
    #[serde(default)]
    bottom: AnchorBottomKey,
    /// While the app is scrolled up, the last row above its prompt box (or
    /// the last row of the screen, for `whole_recent`) matches one of these.
    /// One blank row may follow it (fork issue 606). Empty: herdr cannot tell.
    #[serde(default)]
    scrolled_line_regex: Vec<String>,
}

#[derive(Debug, Deserialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum AnchorBottomKey {
    #[default]
    End,
    CtrlEnd,
}

fn default_anchor_region() -> String {
    "above_prompt_box".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorRegion {
    AbovePromptBox,
    WholeRecent,
}

/// A compiled `[answer_anchor]`.
#[derive(Debug, Clone)]
pub(crate) struct AnswerAnchor {
    region: AnchorRegion,
    prompt: Vec<Regex>,
    answer: Vec<Regex>,
    pinned_top_rows: usize,
    bottom: PaneApplicationScrollIntent,
    scrolled: Vec<Regex>,
}

/// The last turn found on one screen: its prompt row and, when it is on the
/// screen, the row of the first answer line after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LastTurn {
    pub(crate) prompt_row: usize,
    pub(crate) answer_row: Option<usize>,
}

impl ManifestAnswerAnchor {
    pub(super) fn validate(&self) -> Result<(), String> {
        region_of(&self.region)?;
        for (name, list, required) in [
            ("prompt_line_regex", &self.prompt_line_regex, true),
            ("answer_line_regex", &self.answer_line_regex, true),
            ("scrolled_line_regex", &self.scrolled_line_regex, false),
        ] {
            if required && list.is_empty() {
                return Err(format!("answer_anchor.{name} must not be empty"));
            }
            if list.len() > MAX_ANCHOR_REGEXES {
                return Err(format!(
                    "answer_anchor.{name} has {} entries, max is {MAX_ANCHOR_REGEXES}",
                    list.len()
                ));
            }
            if let Some(long) = list
                .iter()
                .find(|value| value.chars().count() > MAX_ANCHOR_REGEX_CHARS)
            {
                return Err(format!(
                    "answer_anchor.{name} entry exceeds max length {MAX_ANCHOR_REGEX_CHARS}: {long}"
                ));
            }
        }
        if self.pinned_top_rows > MAX_PINNED_TOP_ROWS {
            return Err(format!(
                "answer_anchor.pinned_top_rows is {}, max is {MAX_PINNED_TOP_ROWS}",
                self.pinned_top_rows
            ));
        }
        // Compile here too, so a cached manifest with a bad anchor is refused
        // before it replaces a working one.
        self.compile().map(|_| ())
    }

    pub(super) fn compile(&self) -> Result<AnswerAnchor, String> {
        let compile = |name: &str, list: &[String]| {
            list.iter()
                .map(|pattern| {
                    super::manifest::compile_manifest_regex(pattern)
                        .map_err(|err| format!("answer_anchor.{name} {pattern:?}: {err}"))
                })
                .collect::<Result<Vec<_>, _>>()
        };
        Ok(AnswerAnchor {
            region: region_of(&self.region)?,
            prompt: compile("prompt_line_regex", &self.prompt_line_regex)?,
            answer: compile("answer_line_regex", &self.answer_line_regex)?,
            pinned_top_rows: self.pinned_top_rows,
            bottom: match self.bottom {
                AnchorBottomKey::End => PaneApplicationScrollIntent::End,
                AnchorBottomKey::CtrlEnd => PaneApplicationScrollIntent::CtrlEnd,
            },
            scrolled: compile("scrolled_line_regex", &self.scrolled_line_regex)?,
        })
    }
}

fn region_of(name: &str) -> Result<AnchorRegion, String> {
    match name.trim() {
        "above_prompt_box" => Ok(AnchorRegion::AbovePromptBox),
        "whole_recent" => Ok(AnchorRegion::WholeRecent),
        other => Err(format!(
            "answer_anchor.region {other:?} is not above_prompt_box or whole_recent"
        )),
    }
}

impl AnswerAnchor {
    pub(crate) fn pinned_top_rows(&self) -> usize {
        self.pinned_top_rows
    }

    pub(crate) fn bottom_intent(&self) -> PaneApplicationScrollIntent {
        self.bottom
    }

    /// The scrolling rows of a detection screen, row 0 first.
    pub(crate) fn content_rows<'a>(&self, screen: &'a str) -> Vec<&'a str> {
        let region = match self.region {
            AnchorRegion::AbovePromptBox => super::manifest::above_prompt_box(screen),
            AnchorRegion::WholeRecent => screen,
        };
        region.lines().collect()
    }

    /// Whether a detection screen shows the app scrolled up from its bottom.
    /// Only the last row above the prompt box counts, touching it or with one
    /// blank row between; the app's own hints at the right edge are skipped
    /// (fork issue 626). Without a prompt box there is no such row, so the same
    /// words in the transcript do not count.
    pub(crate) fn shows_scrolled_up(&self, screen: &str) -> bool {
        if self.scrolled.is_empty() {
            return false;
        }
        let (region, box_width) = match self.region {
            AnchorRegion::AbovePromptBox => {
                let above = super::manifest::above_prompt_box(screen);
                if above.len() == screen.len() {
                    return false;
                }
                let border = screen[above.len()..].lines().next().unwrap_or_default();
                (above, border.trim_end().chars().count())
            }
            AnchorRegion::WholeRecent => (screen.trim_end(), usize::MAX),
        };
        let mut rows = region.lines().rev().peekable();
        for _ in 0..MAX_HINT_ROWS {
            rows.next_if(|row| is_right_edge_hint(row, box_width) && !self.is_scrolled_marker(row));
        }
        rows.take(2)
            .find(|row| !row.trim().is_empty())
            .is_some_and(|row| self.is_scrolled_marker(row))
    }

    fn is_scrolled_marker(&self, row: &str) -> bool {
        self.scrolled.iter().any(|regex| regex.is_match(row))
    }

    fn is_prompt(&self, row: &str) -> bool {
        self.prompt.iter().any(|regex| regex.is_match(row))
    }

    fn is_answer(&self, row: &str) -> bool {
        self.answer.iter().any(|regex| regex.is_match(row))
    }

    /// The lowest prompt row on the screen and the first answer row below
    /// it. The pinned rows are skipped unless `include_pinned` (the top of
    /// the transcript, where nothing is pinned): a pinned prompt can be the
    /// last one while the screen is in the middle of its answer, where the
    /// next answer row would be a later block, not the start.
    pub(crate) fn last_turn(&self, rows: &[&str], include_pinned: bool) -> Option<LastTurn> {
        let first = if include_pinned {
            0
        } else {
            self.pinned_top_rows
        };
        let prompt_row = (first..rows.len())
            .rev()
            .find(|&index| self.is_prompt(rows[index]))?;
        Some(LastTurn {
            prompt_row,
            answer_row: self.answer_after(rows, prompt_row),
        })
    }

    /// The first answer row below `prompt_row`.
    pub(crate) fn answer_after(&self, rows: &[&str], prompt_row: usize) -> Option<usize> {
        (prompt_row + 1..rows.len()).find(|&index| self.is_answer(rows[index]))
    }

    /// Where the row whose [`row_key`] is `key` is now. The screen moved
    /// `towards_top` (content up, a scroll down) or the other way, so the
    /// copy that can be the same row is the lowest one not below `previous`
    /// or the highest one not above it. Pinned rows never count.
    pub(crate) fn follow_row(
        &self,
        rows: &[&str],
        key: &str,
        previous: usize,
        towards_top: bool,
    ) -> Option<usize> {
        let is_copy = |index: &usize| row_key(rows[*index]) == key;
        if towards_top {
            let end = previous.saturating_add(1).min(rows.len());
            (self.pinned_top_rows..end).rev().find(is_copy)
        } else {
            (previous.max(self.pinned_top_rows)..rows.len()).find(is_copy)
        }
    }
}

/// A row as text that stays the same while it scrolls: trailing blanks go,
/// and so does anything after a gap of three or more spaces, where an app
/// overlays a hint on its last row (Claude Code's `Jump to bottom` pill).
pub(crate) fn row_key(row: &str) -> String {
    let row = row.trim_end();
    let start = row.len() - row.trim_start().len();
    let body = &row[start..];
    let cut = body.find("   ").map_or(body.len(), |index| index);
    row[..start + cut].trim_end().to_string()
}

/// Rows of hints an app stacks between its scrolled-up button and its prompt box.
const MAX_HINT_ROWS: usize = 3;

/// Whether `row` is only a short text at the right edge of a box `width` wide,
/// such as Claude Code's `new task? /clear to save 210.3k tokens`.
fn is_right_edge_hint(row: &str, width: usize) -> bool {
    let row = row.trim_end();
    let end = row.chars().count();
    let indent = end - row.trim_start().chars().count();
    end > 0 && indent >= 8 && end.abs_diff(width) <= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(pinned: usize) -> AnswerAnchor {
        ManifestAnswerAnchor {
            region: "whole_recent".into(),
            prompt_line_regex: vec!["^> \\S".into()],
            answer_line_regex: vec!["^\\* ".into()],
            pinned_top_rows: pinned,
            bottom: AnchorBottomKey::CtrlEnd,
            scrolled_line_regex: Vec::new(),
        }
        .compile()
        .expect("anchor compiles")
    }

    #[test]
    fn last_turn_takes_the_lowest_prompt_and_the_first_answer_after_it() {
        let rows = [
            "> old question",
            "* old answer",
            "> new question",
            "  wrapped",
            "* first block",
            "  text",
            "* tool block",
        ];
        assert_eq!(
            anchor(0).last_turn(&rows, false),
            Some(LastTurn {
                prompt_row: 2,
                answer_row: Some(4)
            })
        );
    }

    #[test]
    fn a_pinned_prompt_is_not_a_turn_start_unless_asked() {
        let rows = ["> new question", "  text", "* tool block"];
        assert_eq!(anchor(1).last_turn(&rows, false), None);
        assert_eq!(
            anchor(1).last_turn(&rows, true),
            Some(LastTurn {
                prompt_row: 0,
                answer_row: Some(2)
            })
        );
    }

    #[test]
    fn a_prompt_without_its_answer_on_screen_has_no_answer_row() {
        let rows = ["  text", "> question", "  more prompt"];
        assert_eq!(
            anchor(0).last_turn(&rows, false),
            Some(LastTurn {
                prompt_row: 1,
                answer_row: None
            })
        );
    }

    #[test]
    fn row_key_drops_an_overlaid_hint_and_keeps_indentation() {
        assert_eq!(
            row_key("  8. row 8: gamma        Jump to bottom ↓  "),
            "  8. row 8: gamma"
        );
        assert_eq!(
            row_key("* the answer, two  spaces"),
            "* the answer, two  spaces"
        );
        assert_eq!(row_key("   "), "");
    }

    #[test]
    fn follow_row_picks_the_copy_the_scroll_can_have_moved_to() {
        let rows = ["> pinned", "* same", "x", "* same", "y", "* same"];
        let anchor = anchor(1);
        assert_eq!(anchor.follow_row(&rows, "* same", 4, true), Some(3));
        assert_eq!(anchor.follow_row(&rows, "* same", 0, true), None);
        assert_eq!(anchor.follow_row(&rows, "* same", 2, false), Some(3));
        assert_eq!(anchor.follow_row(&rows, "> pinned", 3, true), None);
    }

    #[test]
    fn above_prompt_box_region_stops_at_the_input_box() {
        let anchor = ManifestAnswerAnchor {
            region: "above_prompt_box".into(),
            prompt_line_regex: vec!["^> ".into()],
            answer_line_regex: vec!["^\\* ".into()],
            pinned_top_rows: 0,
            bottom: AnchorBottomKey::End,
            scrolled_line_regex: Vec::new(),
        }
        .compile()
        .expect("anchor compiles");
        let screen = "> asked\n* answer\n──────\n> typed\n──────\nfooter";
        assert_eq!(anchor.content_rows(screen), vec!["> asked", "* answer"]);
        assert_eq!(anchor.bottom_intent(), PaneApplicationScrollIntent::End);
    }

    #[test]
    fn scrolled_marker_is_the_pill_on_the_row_above_the_prompt_box() {
        let anchor = ManifestAnswerAnchor {
            region: "above_prompt_box".into(),
            prompt_line_regex: vec!["^> ".into()],
            answer_line_regex: vec!["^\\* ".into()],
            pinned_top_rows: 0,
            bottom: AnchorBottomKey::CtrlEnd,
            scrolled_line_regex: vec!["(?:^|\\s)to the end ↓(?:\\s|$)".into()],
        }
        .compile()
        .expect("anchor compiles");
        let screen = |above: &str| format!("> asked\n{above}\n──────\n> typed\n──────\nfooter ↓");
        for scrolled in [
            "            to the end ↓",
            "  text to the end ↓",
            "  text to the end ↓ text",
            "  text to the end ↓\n",
        ] {
            assert!(anchor.shows_scrolled_up(&screen(scrolled)), "{scrolled}");
        }
        for at_bottom in [
            "* the button says to the end ↓\n  and more",
            "* the button says to the end ↓\n\n",
            "* it goes to the end",
        ] {
            assert!(!anchor.shows_scrolled_up(&screen(at_bottom)), "{at_bottom}");
        }
        // Fork issue 626: hints at the right edge of the box are skipped.
        let screen = |above: &str| format!("> asked\n{above}\n{}\n> typed\n────", "─".repeat(40));
        let hint = format!("{:>39}", "clear to save tokens");
        for (above, scrolled) in [
            (format!("  text to the end ↓ text\n{hint}"), true),
            (format!("  text to the end ↓\n{hint}\n{hint}\n{hint}"), true),
            (
                format!("  text to the end ↓\n{hint}\n{hint}\n{hint}\n{hint}"),
                false,
            ),
            (format!("  text to the end ↓\n* more\n{hint}"), false),
            (format!("  text to the end ↓\n{:>30}", "code"), false),
            (format!("{:>39}", "to the end ↓"), true),
        ] {
            assert_eq!(
                anchor.shows_scrolled_up(&screen(&above)),
                scrolled,
                "{above}"
            );
        }
        assert!(
            !anchor.shows_scrolled_up("> asked\n  to the end ↓"),
            "no prompt box, no row above it"
        );
    }

    #[test]
    fn an_anchor_without_a_scrolled_marker_never_reads_scrolled() {
        assert!(!anchor(0).shows_scrolled_up("> asked\n* answer"));
        let mut manifest = ManifestAnswerAnchor {
            region: "whole_recent".into(),
            prompt_line_regex: vec!["^> ".into()],
            answer_line_regex: vec!["^\\* ".into()],
            pinned_top_rows: 0,
            bottom: AnchorBottomKey::End,
            scrolled_line_regex: vec!["more below$".into()],
        };
        assert!(manifest
            .compile()
            .expect("anchor compiles")
            .shows_scrolled_up("* answer\n  more below\n\n"));
        manifest.scrolled_line_regex = vec!["(".into()];
        assert!(manifest
            .validate()
            .unwrap_err()
            .contains("scrolled_line_regex"));
    }

    #[test]
    fn validation_refuses_empty_lists_bad_regions_and_bad_regexes() {
        let base = ManifestAnswerAnchor {
            region: "whole_recent".into(),
            prompt_line_regex: vec!["^> ".into()],
            answer_line_regex: vec!["^\\* ".into()],
            pinned_top_rows: 0,
            bottom: AnchorBottomKey::End,
            scrolled_line_regex: Vec::new(),
        };
        let mut empty = base.clone();
        empty.answer_line_regex.clear();
        assert!(empty.validate().unwrap_err().contains("answer_line_regex"));
        let mut region = base.clone();
        region.region = "after_last_horizontal_rule".into();
        assert!(region.validate().unwrap_err().contains("region"));
        let mut pinned = base.clone();
        pinned.pinned_top_rows = 99;
        assert!(pinned.validate().is_err());
        let mut regex = base;
        regex.prompt_line_regex = vec!["(".into()];
        assert!(regex.validate().unwrap_err().contains("prompt_line_regex"));
        assert!(regex.compile().unwrap_err().contains("prompt_line_regex"));
    }
}
