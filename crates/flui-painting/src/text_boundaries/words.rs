//! The words of a text: ICU4X's segmentation by UAX #29, put right where a dictionary has a part in it (ADR-0627).

use std::ops::Range;
use std::sync::LazyLock;

use icu_segmenter::WordSegmenter;
use icu_segmenter::iterators::GraphemeClusterBreakIterator;
use icu_segmenter::options::WordBreakInvariantOptions;
use icu_segmenter::scaffold::Utf8;

use super::dictionaries::Dictionaries;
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
        // The end of the last grapheme that was looked up: no byte is read again for the next.
        let mut past = 0;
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
                if end < past {
                    continue;
                }
                if end > past {
                    past = grapheme_end(text, start.max(past), end);
                    if end < past {
                        continue;
                    }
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

/// The end of the grapheme of `text` that holds the character before `end`: `end`, or a place past it.
/// `from` is a grapheme boundary before `end`.
fn grapheme_end(text: &str, from: usize, end: usize) -> usize {
    // No two of the characters before the combining marks are one grapheme, but for CR LF, and
    // that is one word segment.
    let stands_alone = |c| c < '\u{300}';
    if text[..end].ends_with(stands_alone) && text[end..].starts_with(stands_alone) {
        return end;
    }
    let mut ends = grapheme_segmenter().segment_str(&text[from..]);
    ends.find(|&at| from + at >= end)
        .map_or(text.len(), |at| from + at)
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

    /// A number sign (U+0600) is one grapheme with the bracket or the space after it, and a virama joins
    /// the letters beside it: none of those is told by a dictionary.
    #[test]
    fn no_word_ends_inside_a_grapheme() {
        let chain = "\u{eb8}\u{301}".repeat(200);
        for text in [
            "\u{600}(",
            "\u{605} a",
            "ច\u{94D}क",
            "か\u{3099}くせい",
            &chain,
        ] {
            for words in [Words::of_this_build(), &Words::by(Dictionaries::NONE)] {
                let graphemes: Vec<usize> = grapheme_segmenter().segment_str(text).collect();
                let bounds: Vec<usize> = words.boundaries(text).collect();
                assert!(
                    bounds.iter().all(|at| graphemes.contains(at)),
                    "{text}: {bounds:?}"
                );
                assert_eq!(bounds.last(), Some(&text.len()), "{text}");
            }
        }
    }
}
