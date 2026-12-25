//! How well a query matches a target of the sidebar search and of Go to
//! (openspec sidebar-search D4). Pure: use is in `search_use`.

/// One text of a target the query is matched against.
#[derive(Clone, Copy, Debug)]
pub(super) struct Field<'a> {
    pub(super) text: &'a str,
    pub(super) kind: FieldKind,
}

/// What a field holds: how much a match in it is worth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldKind {
    /// A space or agent name; the only kind matched by letters in order.
    Name,
    /// A terminal title, tab name, branch or agent kind.
    Title,
    /// A folder path or an id.
    Detail,
}

impl FieldKind {
    fn scale(self) -> f64 {
        match self {
            Self::Name => 1.0,
            Self::Title => 0.7,
            Self::Detail => 0.25,
        }
    }
}

// Use multiplies a quality by at most `search_use::PICK_BOOST` (2.6). The two
// gaps under `WORD_START` are wider than that, and so is the one between a
// piece of a Detail and a word start of a Name: use alone lifts no match
// across them.
const WHOLE: f64 = 100.0;
const START: f64 = 80.0;
const WORD_START: f64 = 60.0;
const INSIDE: f64 = 20.0;
const LETTERS: f64 = 4.0;

/// How well `query` matches `fields`, higher is better; `None` when one of
/// its words matches no field. A query with no words matches everything
/// alike, at 0, so it leaves a list in its own order.
pub(super) fn quality(query: &str, fields: &[Field<'_>]) -> Option<f64> {
    let words = folded_words(query);
    if words.is_empty() {
        return Some(0.0);
    }
    let fields = fields
        .iter()
        .map(|field| (fold(field.text.trim()), field.kind))
        .filter(|(text, _)| !text.is_empty())
        .collect::<Vec<_>>();
    let mut sum = 0.0;
    for word in &words {
        let best = fields
            .iter()
            .filter_map(|(text, kind)| word_quality(word, text, *kind))
            .max_by(f64::total_cmp)?;
        sum += best;
    }
    Some(sum / words.len() as f64)
}

/// The score a list is sorted by, highest first; equal scores keep the
/// list's own order.
pub(super) fn score(quality: f64, boost: f64) -> f64 {
    quality * boost
}

/// The words of `query`, lowercase and without accents.
pub(super) fn folded_words(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(fold)
        .filter(|word| !word.is_empty())
        .collect()
}

fn word_quality(word: &str, text: &str, kind: FieldKind) -> Option<f64> {
    let class = if word == text {
        WHOLE
    } else if text.starts_with(word) {
        START
    } else if starts_a_word(word, text) {
        WORD_START
    } else if text.contains(word) {
        INSIDE
    } else if kind == FieldKind::Name && letters_in_order(word, text) {
        LETTERS
    } else {
        return None;
    };
    Some(class * kind.scale())
}

/// Whether `word` is in `text` at a word's start. A word that begins with a
/// sign, as `/repo`, is at a start wherever it is.
fn starts_a_word(word: &str, text: &str) -> bool {
    let sign = |letter: char| !letter.is_alphanumeric();
    text.char_indices().any(|(at, letter)| {
        text[at..].starts_with(word)
            && (sign(letter) || text[..at].chars().next_back().is_none_or(sign))
    })
}

fn letters_in_order(word: &str, text: &str) -> bool {
    let mut rest = text.chars();
    word.chars().all(|letter| rest.any(|other| other == letter))
}

/// Lowercase, with the accents of the Latin letters dropped.
fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for letter in text.chars().flat_map(char::to_lowercase) {
        match letter {
            'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' => folded.push('a'),
            'æ' => folded.push_str("ae"),
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => folded.push('c'),
            'ď' | 'đ' | 'ð' => folded.push('d'),
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => folded.push('e'),
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => folded.push('g'),
            'ĥ' | 'ħ' => folded.push('h'),
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ǐ' => folded.push('i'),
            'ĵ' => folded.push('j'),
            'ķ' => folded.push('k'),
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => folded.push('l'),
            'ñ' | 'ń' | 'ņ' | 'ň' => folded.push('n'),
            'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ǒ' => folded.push('o'),
            'œ' => folded.push_str("oe"),
            'ŕ' | 'ŗ' | 'ř' => folded.push('r'),
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => folded.push('s'),
            'ß' => folded.push_str("ss"),
            'ţ' | 'ť' | 'ŧ' | 'ț' => folded.push('t'),
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ǔ' => folded.push('u'),
            'ŵ' => folded.push('w'),
            'ý' | 'ÿ' | 'ŷ' => folded.push('y'),
            'ź' | 'ż' | 'ž' => folded.push('z'),
            // Combining accents: macOS paths write `é` as `e` and one of these.
            '\u{300}'..='\u{36f}' => {}
            other => folded.push(other),
        }
    }
    folded
}

#[cfg(test)]
mod tests {
    use super::super::search_use::{MAX_USE_BOOST, PICK_BOOST};
    use super::*;

    fn field(text: &str, kind: FieldKind) -> Field<'_> {
        Field { text, kind }
    }

    fn name(query: &str, text: &str) -> Option<f64> {
        quality(query, &[field(text, FieldKind::Name)])
    }

    #[test]
    fn the_classes_rank_whole_start_word_start_inside_then_letters_in_order() {
        let classes = [
            name("core", "core"),
            name("core", "core-api"),
            name("core", "herdr-core"),
            name("core", "encore"),
            name("core", "c-o-r-e"),
        ]
        .map(|quality| quality.expect("a match"));
        assert!(
            classes.windows(2).all(|pair| pair[0] > pair[1]),
            "{classes:?}"
        );
        assert_eq!(name("core", "cero"), None);
        assert!(name("hcor", "herdr-core").is_some());
        assert_eq!(name("rh", "herdr"), None);
    }

    #[test]
    fn a_later_word_start_beats_an_earlier_match_inside_a_word() {
        assert_eq!(name("core", "encore core"), name("core", "herdr core"));
    }

    #[test]
    fn a_name_beats_a_title_beats_a_detail() {
        let of = |kind| quality("dire", &[field("direction", kind)]).expect("a match");
        assert!(of(FieldKind::Name) > of(FieldKind::Title));
        assert!(of(FieldKind::Title) > of(FieldKind::Detail));
    }

    #[test]
    fn only_a_name_matches_scattered_letters() {
        for kind in [FieldKind::Title, FieldKind::Detail] {
            assert_eq!(quality("hcor", &[field("/dev/herdr-core", kind)]), None);
            assert!(quality("herd", &[field("/dev/herdr-core", kind)]).is_some());
        }
    }

    #[test]
    fn use_never_lifts_a_match_across_the_wide_gaps() {
        let word_start = name("dire", "my direction").expect("word start");
        let scattered = name("dire", "do it here").expect("letters in order");
        let inside = name("dire", "indirect").expect("inside a word");
        let folder = quality(
            "dire",
            &[field("/dev/direction-clipper", FieldKind::Detail)],
        )
        .expect("folder");
        for boost in [MAX_USE_BOOST, PICK_BOOST] {
            assert!(score(scattered, boost) < score(word_start, 1.0));
            assert!(score(inside, boost) < score(word_start, 1.0));
            assert!(score(folder, boost) < score(word_start, 1.0));
            assert!(score(scattered, boost) < score(folder, 1.0));
        }
        // Between a name's start and its later words, use decides.
        let start = name("dire", "direction").expect("start");
        assert!(score(word_start, MAX_USE_BOOST) > score(start, 1.0));
    }

    #[test]
    fn every_word_has_to_match_a_field_and_the_quality_is_their_mean() {
        let fields = [
            field("herdr", FieldKind::Name),
            field("review", FieldKind::Title),
        ];
        let herdr = quality("herdr", &fields).expect("name");
        let review = quality("review", &fields).expect("title");
        assert_eq!(
            quality("review  herdr", &fields),
            Some((herdr + review) / 2.0)
        );
        assert_eq!(quality("herdr missing", &fields), None);
        assert_eq!(quality("herdr", &[]), None);
    }

    #[test]
    fn a_query_without_words_matches_everything_at_zero() {
        assert_eq!(name("  ", "herdr"), Some(0.0));
        assert_eq!(quality("", &[]), Some(0.0));
    }

    #[test]
    fn case_and_accents_do_not_matter() {
        assert_eq!(name("CAFE", "Café"), name("cafe", "cafe"));
        assert_eq!(name("café", "CAFE"), name("cafe", "cafe"));
        assert_eq!(name("cafe", "cafe\u{301}"), name("cafe", "cafe"));
        assert_eq!(name("strasse", "Straße"), name("strasse", "strasse"));
        assert_eq!(name("perche", "il perché"), name("perche", "il perche"));
        assert!(name("東京", "新東京").is_some());
    }
}
