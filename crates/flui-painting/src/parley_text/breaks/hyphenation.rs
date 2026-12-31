//! Where the words of a text are parted with a hyphen, by the patterns of their language
//! (ADR-0631 §3).

use super::Kind;
use crate::parley_text::shape::ParagraphSpec;

/// Tells `found` the places a word of `paragraph`, whose spans hold `text`, may be parted at, in order, and
/// what is shown there.
/// A build without patterns has none.
#[cfg(not(feature = "english-hyphenation"))]
pub(super) fn places(_paragraph: &ParagraphSpec<'_>, _text: &str, _found: impl FnMut(usize, Kind)) {
}

#[cfg(feature = "english-hyphenation")]
pub(super) use patterns::places;

#[cfg(feature = "english-hyphenation")]
mod patterns {
    use std::ops::Range;

    use hypher::Lang;
    use icu_properties::props::{GraphemeClusterBreak, Script};
    use parley_data::Properties;

    use super::{Kind, ParagraphSpec};
    use crate::typography::{TextLanguage, TextStyle};

    /// The shortest word that is parted, in characters: a hyphen takes the room of one.
    const SHORTEST: usize = 5;

    pub(in crate::parley_text::breaks) fn places(
        paragraph: &ParagraphSpec<'_>,
        text: &str,
        mut found: impl FnMut(usize, Kind),
    ) {
        for (stretch, language) in stretches(paragraph) {
            let Some(patterns) = language.and_then(patterns_of) else {
                continue;
            };
            // The scripts of India part a word with nothing to show it.
            let kind = match patterns.hyphenation_character() {
                Some(_) => Kind::Hyphen,
                None => Kind::Unmarked,
            };
            for word in words(&text[stretch.clone()]) {
                let start = stretch.start + word.start;
                let word = &text[start..stretch.start + word.end];
                let mut at = 0;
                for part in hypher::hyphenate(word, patterns) {
                    at += part.len();
                    if word[at..].chars().next().is_some_and(|next| !extends(next)) {
                        found(start + at, kind);
                    }
                }
            }
        }
    }

    fn patterns_of(language: TextLanguage) -> Option<Lang> {
        Lang::from_iso(language.two_letters()?)
    }

    /// The stretches of the text in one language each, in order.
    fn stretches(
        paragraph: &ParagraphSpec<'_>,
    ) -> impl Iterator<Item = (Range<usize>, Option<TextLanguage>)> {
        let default = paragraph
            .default_style
            .and_then(TextStyle::language)
            .or(paragraph.language);
        let mut end = 0;
        let mut spans = paragraph
            .spans
            .iter()
            .map(move |(text, style)| {
                let language = style.as_ref().and_then(TextStyle::language);
                (text.len(), language.or(default))
            })
            .peekable();
        std::iter::from_fn(move || {
            let (length, language) = spans.next()?;
            let start = end;
            end += length;
            while let Some((length, _)) = spans.next_if(|(_, other)| *other == language) {
                end += length;
            }
            Some((start..end, language))
        })
    }

    /// The words of `text` that may be parted: long enough, with no place their author chose, and no
    /// part of an address or a name in code.
    fn words(text: &str) -> impl Iterator<Item = Range<usize>> {
        let tokens = text.split_whitespace().filter(|token| !is_address(token));
        tokens
            .flat_map(|token| of_one_script(token).map(move |word| (token, word)))
            .filter(|(token, word)| may_be_parted(token, word))
            .map(|(_, word)| {
                let start = offset_in(text, word);
                start..start + word.len()
            })
    }

    /// The stretches of `token` that are letters of one script. A line may end between two scripts
    /// already (`한국company`), and shows no hyphen there.
    fn of_one_script(token: &str) -> impl Iterator<Item = &str> {
        let mut rest = token;
        std::iter::from_fn(move || {
            rest = rest.trim_start_matches(|c| !is_of_a_word(c));
            let mut script = None;
            let is_past = |c: char| {
                let own = Properties::get(c).script();
                let has_one = !matches!(own, Script::Common | Script::Inherited);
                !is_of_a_word(c) || has_one && *script.get_or_insert(own) != own
            };
            let (word, after) = rest.split_at(rest.find(is_past).unwrap_or(rest.len()));
            rest = after;
            (!word.is_empty()).then_some(word)
        })
    }

    /// Where `part`, a slice of `whole`, starts in it.
    fn offset_in(whole: &str, part: &str) -> usize {
        part.as_ptr().addr() - whole.as_ptr().addr()
    }

    /// Whether `c` stands inside a word: a letter, what is written on one, or a character that shows
    /// nothing and says whether a line ends beside it.
    fn is_of_a_word(c: char) -> bool {
        c.is_alphabetic() || says_where_a_line_ends(c) || extends(c)
    }

    /// Whether `c` belongs to the character before it.
    fn extends(c: char) -> bool {
        // The first character of the class is a combining accent.
        c >= FIRST_ACCENT
            && matches!(
                Properties::get(c).grapheme_cluster_break(),
                GraphemeClusterBreak::Extend
                    | GraphemeClusterBreak::SpacingMark
                    | GraphemeClusterBreak::ZWJ
            )
    }

    const FIRST_ACCENT: char = '\u{300}';

    /// The soft hyphen, the zero width space and the word joiner.
    fn says_where_a_line_ends(c: char) -> bool {
        matches!(c, '\u{ad}' | '\u{200b}' | '\u{2060}')
    }

    /// Whether `token`, a stretch of text without white space, names a place: a hyphen inside it would be
    /// read as a part of it.
    fn is_address(token: &str) -> bool {
        let inner_dot = |(at, _): (usize, &str)| {
            let beside = [
                token[..at].chars().next_back(),
                token[at + 1..].chars().next(),
            ];
            beside.iter().all(|c| c.is_some_and(char::is_alphanumeric))
        };
        token.contains(['@', '\\', '_'])
            || token.contains("://")
            || token.matches('/').nth(1).is_some()
            || token.match_indices('.').any(inner_dot)
    }

    fn may_be_parted(token: &str, word: &str) -> bool {
        // Accents apart from their letters are in no pattern.
        let is_unknown =
            |c: char| says_where_a_line_ends(c) || matches!(c, FIRST_ACCENT..='\u{36f}');
        let at = offset_in(token, word);
        let says_so = |c: char| c.is_numeric() || says_where_a_line_ends(c);
        let is_held =
            token[..at].ends_with(says_so) || token[at + word.len()..].starts_with(says_so);
        // `JavaScript` is a name, and `SEHENSWÜRDIGKEITEN` a word.
        let mut cased = word.chars();
        let has_a_capital_after_a_small_letter =
            cased.any(char::is_lowercase) && cased.any(char::is_uppercase);
        word.chars().nth(SHORTEST - 1).is_some()
            && !is_held
            && !has_a_capital_after_a_small_letter
            && !word.contains(is_unknown)
    }

    #[cfg(test)]
    mod tests {
        use super::words;

        #[test]
        fn a_word_is_parted_where_nothing_forbids_it() {
            let text = "The internationalisation, of well-established SEHENSWÜRDIGKEITEN (naïveté) 한국company galaxy폰.";
            let found: Vec<_> = words(text).map(|word| &text[word]).collect();
            assert_eq!(
                found,
                [
                    "internationalisation",
                    "established",
                    "SEHENSWÜRDIGKEITEN",
                    "naïveté",
                    "company",
                    "galaxy"
                ]
            );
        }

        #[test]
        fn an_address_a_name_and_a_word_its_author_parted_stay_whole() {
            let text = "https://example www.example.com someone@example /usr/local/share \
                C:\\Windows snake_cased JavaScript hundred42 42hundred inter\u{ad}national \
                never\u{2060}parted 한국\u{2060}company cafe\u{301}teria word";
            let found: Vec<_> = words(text).map(|word| &text[word]).collect();
            assert_eq!(found, Vec::<&str>::new());
        }
    }
}
