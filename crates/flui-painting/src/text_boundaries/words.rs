//! The words of a text: ICU4X's segmentation by UAX #29, put right where a dictionary has a part in it (ADR-0627).

use std::ops::Range;
use std::sync::LazyLock;

use icu_segmenter::WordSegmenter;
use icu_segmenter::iterators::GraphemeClusterBreakIterator;
use icu_segmenter::options::WordBreakInvariantOptions;
use icu_segmenter::scaffold::Utf8;

use super::dictionaries::{Dictionaries, needs_a_dictionary};
use super::grapheme_segmenter;

/// Tells the words of a text by the dictionaries it was made with.
pub(super) struct Words {
    segmenter: WordSegmenter,
    dictionaries: Dictionaries,
}

impl Words {
    /// The one of this build, made once for the process.
    pub(super) fn of_this_build() -> &'static Self {
        static WORDS: LazyLock<Words> = LazyLock::new(|| Words::by(Dictionaries::OF_THIS_BUILD));
        &WORDS
    }

    #[expect(
        clippy::expect_used,
        reason = "a dictionary fails to load only where the provider answers another error than an unknown one"
    )]
    fn by(dictionaries: Dictionaries) -> Self {
        let mut segmenter =
            WordSegmenter::new_for_non_complex_scripts(WordBreakInvariantOptions::default())
                .static_to_owned();
        segmenter
            .load_dictionary_unstable(&dictionaries)
            .expect("BUG: a dictionary that is not held is refused as unknown");
        Self {
            segmenter,
            dictionaries,
        }
    }

    /// The word boundaries of `text`: those ICU4X finds, but for the ones inside a grapheme, and one
    /// before each grapheme whose words a dictionary tells that is not held.
    ///
    /// ICU4X joins a run of such graphemes into one segment, by which a double tap on a sentence of
    /// Chinese would select all of it, where UAX #29 ends a word after each (WB999). And it ends a
    /// run of a script before a mark of no script, so between a kana and its voiced sound mark.
    pub(super) fn boundaries<'t>(&'t self, text: &'t str) -> impl Iterator<Item = usize> + 't {
        let segmenter = self.segmenter.as_borrowed();
        let mut found = segmenter.segment_str(text);
        let mut start = 0;
        // The segment being cut: where it is, and those of its graphemes that are still to come.
        let mut cutting: Option<(
            Range<usize>,
            GraphemeClusterBreakIterator<'static, 't, Utf8>,
        )> = None;
        std::iter::from_fn(move || {
            loop {
                if let Some((segment, graphemes)) = &mut cutting {
                    let cut = graphemes
                        .map(|at| segment.start + at)
                        .filter(|at| segment.start < *at && *at < segment.end)
                        .find(|&at| text[at..].starts_with(|c| self.dictionaries.lack(c)));
                    let end = segment.end;
                    if cut.is_none() {
                        cutting = None;
                    }
                    return Some(cut.unwrap_or(end));
                }
                let end = found.next()?;
                if is_inside_a_grapheme(text, start, end) {
                    continue;
                }
                let segment = start..end;
                start = end;
                let characters = &text[segment.clone()];
                if !characters.contains(|c| self.dictionaries.lack(c)) {
                    return Some(end);
                }
                cutting = Some((segment, grapheme_segmenter().segment_str(characters)));
            }
        })
    }
}

/// Whether `end`, a word boundary after `start`, is inside a grapheme of `text`, which it is only
/// beside a character whose words a dictionary tells. `start` is a grapheme boundary.
fn is_inside_a_grapheme(text: &str, start: usize, end: usize) -> bool {
    (text[..end].ends_with(needs_a_dictionary) || text[end..].starts_with(needs_a_dictionary))
        && grapheme_segmenter()
            .segment_str(&text[start..])
            .map(|at| start + at)
            .find(|&at| at >= end)
            != Some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests of the crate turn its dictionaries on, and an application has none until it asks.
    #[test]
    fn without_a_dictionary_each_character_is_a_word() {
        let none = Words::by(Dictionaries::NONE);
        for words in [
            &["我", "们", "喜", "欢", "北", "京"][..],
            &["か\u{3099}", "く", "せ", "い"],
            &["葛\u{E0100}", "城", "市"],
            &["ภ", "า", "ษ", "า", "ไ", "ท", "ย"],
            &["ที่", "นี่"],
            &["ຝ", "ຣັ່", "ງ"],
            &["one", " ", "北", "京", ",", " ", "two"],
        ] {
            let text = words.concat();
            let bounds: Vec<usize> = none.boundaries(&text).collect();
            let found: Vec<&str> = bounds
                .windows(2)
                .map(|bounds| &text[bounds[0]..bounds[1]])
                .collect();
            assert_eq!(found, words);
        }
    }
}
