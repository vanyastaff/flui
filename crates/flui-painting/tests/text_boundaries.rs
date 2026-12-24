//! The grapheme and word boundaries an editor steps through
//! (`flui_painting::text_boundaries`, ADR-0416 §6).

use flui_painting::text_boundaries::{
    grapheme_floor, graphemes, is_grapheme_boundary, next_grapheme_boundary,
    next_lettered_word_end, next_word_start, previous_grapheme_boundary,
    previous_lettered_word_start, previous_word_start, word_segments, word_segments_from,
    word_starts,
};

/// Starting a query at its line, rather than at the text's start,
/// answers what a walk over the whole text answers: every grapheme query
/// at every byte offset, and the word segments from every line, of texts
/// whose lines hold clusters that depend on what precedes them (a CR LF
/// split across the start of a line, regional-indicator pairs, a ZWJ
/// sequence, a combining mark). Fails if a line start is taken somewhere
/// a break is not mandatory, such as between CR and LF.
#[test]
fn a_query_from_its_line_answers_as_the_whole_text_does() {
    let corpus = [
        "ab\r\ncd\n\n\u{1f1fa}\u{1f1f8}\u{1f1eb}\u{1f1f7}\r\n\u{1f468}\u{200d}\u{1f469}",
        "\n\re\u{301}\n x  y\r\n\r\n",
        "\u{915}\u{94d}\u{937}\u{93f}\nfoo bar\u{2019}s 3.14\n",
    ];
    for text in corpus {
        let boundaries: Vec<usize> = graphemes(text)
            .map(|cluster| cluster.start)
            .chain(std::iter::once(text.len()))
            .collect();
        for offset in 0..=text.len() + 1 {
            let clamped = offset.min(text.len());
            let previous = boundaries
                .iter()
                .copied()
                .take_while(|&b| b < clamped)
                .last()
                .unwrap_or(0);
            let next = boundaries
                .iter()
                .copied()
                .find(|&b| b > clamped)
                .unwrap_or(text.len());
            assert_eq!(
                previous_grapheme_boundary(text, offset),
                previous,
                "{text:?} {offset}"
            );
            assert_eq!(
                next_grapheme_boundary(text, offset),
                next,
                "{text:?} {offset}"
            );
            assert_eq!(
                is_grapheme_boundary(text, offset),
                boundaries.contains(&offset),
                "{text:?} {offset}"
            );
            let floor = boundaries
                .iter()
                .copied()
                .take_while(|&b| b <= clamped)
                .last()
                .unwrap_or(0);
            assert_eq!(grapheme_floor(text, offset), floor, "{text:?} {offset}");
        }
        let whole: Vec<_> = word_segments(text).collect();
        for at in 0..=text.len() {
            let from_line: Vec<_> = word_segments_from(text, at).collect();
            assert!(
                whole.ends_with(&from_line),
                "{text:?} from {at}: {from_line:?} is not a tail of {whole:?}"
            );
        }
    }
}

/// A word-wise step, forward or back, lands on the nearest of the word
/// starts the text publishes, from every byte offset and across lines: the
/// caret and a screen reader share one notion of a word.
#[test]
fn a_word_step_lands_on_the_nearest_published_word_start() {
    let corpus = [
        "don't stop, café 42",
        "  lead\n\n  \u{1f468}\u{200d}\u{1f469} x\r\n(foo) bar\u{2019}s",
        "",
        "   ",
    ];
    for text in corpus {
        let starts: Vec<usize> = word_starts(text).collect();
        for offset in 0..=text.len() + 1 {
            let clamped = text.ceil_char_boundary(offset.min(text.len()));
            let next = starts
                .iter()
                .copied()
                .find(|&start| start > clamped)
                .unwrap_or(text.len());
            let previous = starts
                .iter()
                .copied()
                .take_while(|&start| start < clamped)
                .last()
                .unwrap_or(0);
            assert_eq!(next_word_start(text, offset), next, "{text:?} {offset}");
            assert_eq!(
                previous_word_start(text, offset),
                previous,
                "{text:?} {offset}"
            );
        }
    }
}

/// A word ends and starts where its letters and digits do: the space and the punctuation around it
/// are passed over, an apostrophe and a decimal point inside it are not its end, and with no word
/// left that way is the text's end.
#[test]
fn a_lettered_word_passes_over_punctuation() {
    let (quoted, russian) = ("(don't) 3.5!", "привет мир");
    for (text, offset, start, end) in [
        ("one, two", 0, 0, 3),
        ("one, two", 1, 0, 3),
        ("one, two", 3, 0, 8),
        ("one, two", 5, 0, 8),
        ("one, two", 8, 5, 8),
        (quoted, 0, 0, 6),
        (quoted, 6, 1, 11),
        (quoted, 11, 8, 12),
        (quoted, 12, 8, 12),
        ("a\n\nb", 1, 0, 4),
        ("a\n\nb", 3, 0, 4),
        (russian, 1, 0, "привет".len()),
        ("...", 2, 0, 3),
        ("ab", 9, 0, 2),
        ("", 0, 0, 0),
    ] {
        assert_eq!(
            next_lettered_word_end(text, offset),
            end,
            "{text:?} {offset}"
        );
        assert_eq!(
            previous_lettered_word_start(text, offset),
            start,
            "{text:?} {offset}"
        );
    }
}
