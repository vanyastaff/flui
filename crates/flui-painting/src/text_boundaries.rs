//! Grapheme and word boundaries over ICU4X, the segmenters Parley analyses a text
//! with (ADR-0416 §6; `ARCHITECTURE.md`, mapping decision 15), and
//! whether a line may end beside an object replacement character.
//!
//! Hit-testing and carets snap to these boundaries, and an editor that steps
//! its caret through them moves the way the painted text is clustered:
//! one user-perceived character (an extended grapheme cluster, UAX #29) at a
//! time, and one word segment (UAX #29 word boundaries) at a time.
//!
//! They are tailored in one place. A U+FFFC, the character a placeholder is in
//! a text, is a grapheme and a word segment of its own with a boundary on each
//! side: UAX #29 joins a combining mark or a joiner after it and a prepended
//! mark before it to it, and a caret would pass a box with an accent beside it
//! as one character (ADR-0452 §9). Parley makes a box a cluster of its own, and
//! the shaper splits its text beside a U+FFFC with no box, so the painted
//! clusters are the same.
//!
//! Offsets are UTF-8 byte offsets into the text; every boundary is a `char`
//! boundary. ICU4X segments forward only, so a query near an offset starts
//! at the beginning of the line that holds it, just past the last LF before
//! it: a break after LF is mandatory for graphemes (GB4) and words (WB3a), so
//! nothing before it changes the answer, and a query costs the length of its
//! line, not of the text.
//!
//! The words of a script without spaces are told by the dictionaries of this build
//! (`dictionaries.rs`, ADR-0627). Where it does not hold the one a character asks for, each
//! grapheme is a word segment, as UAX #29 says (WB999), and a line ends inside a run of Thai,
//! Khmer or Burmese only where a word is cut. No word segment ends inside a grapheme.
//!
//! The grapheme segmenter is borrowed from compiled data in a `const` block. The
//! word and the line segmenter hold a reference to each dictionary, which no
//! `const` can load, so each is made once for the process and never changes.

use std::ops::Range;
use std::sync::LazyLock;

use icu_segmenter::options::{LineBreakOptions, LineBreakStrictness, LineBreakWordOption};
use icu_segmenter::{
    GraphemeClusterSegmenter, GraphemeClusterSegmenterBorrowed, LineSegmenter,
    LineSegmenterBorrowed,
};

pub(crate) use dictionaries::Dictionaries;
use words::Words;

mod dictionaries;
mod words;

/// The character a placeholder is in a text, box or not.
pub(crate) const OBJECT_REPLACEMENT: char = '\u{FFFC}';

fn grapheme_segmenter() -> GraphemeClusterSegmenterBorrowed<'static> {
    const { GraphemeClusterSegmenter::new() }
}

/// The segmenter Parley's analysis runs over text whose style asks for no other
/// (`SegmenterKey::DEFAULT` in `parley_engine`), with the dictionaries it is given.
pub(crate) fn line_segmenter() -> LineSegmenterBorrowed<'static> {
    static LINES: LazyLock<LineSegmenter> =
        LazyLock::new(|| line_segmenter_with(LineBreakWordOption::Normal));
    LINES.as_borrowed()
}

/// [`line_segmenter`] that ends no line between two letters, those of Chinese, Japanese and Korean
/// among them (`word-break: keep-all` of CSS).
pub(crate) fn line_segmenter_keeping_words() -> LineSegmenterBorrowed<'static> {
    static LINES: LazyLock<LineSegmenter> =
        LazyLock::new(|| line_segmenter_with(LineBreakWordOption::KeepAll));
    LINES.as_borrowed()
}

#[expect(
    clippy::expect_used,
    reason = "a dictionary fails to load only where the provider answers another error than an unknown one"
)]
fn line_segmenter_with(words: LineBreakWordOption) -> LineSegmenter {
    let mut options = LineBreakOptions::default();
    options.strictness = Some(LineBreakStrictness::Strict);
    options.word_option = Some(words);
    let mut segmenter = LineSegmenter::new_for_non_complex_scripts(options).static_to_owned();
    segmenter
        .load_dictionary_unstable(&Dictionaries::OF_LINES)
        .expect("BUG: a dictionary this build lacks is refused as unknown");
    segmenter
}

/// Whether a line may end between `before` and `after`, two characters in a row
/// after `before_before`, by UAX #14 as the line segmenter reads those three.
///
/// A paragraph asks it of the pairs beside a box, which breaks as its U+FFFC
/// does (line break class CB): the line may end on either side of it but where the
/// character there forbids that, as a comma after it does and an opening bracket
/// before it, with a space between them too.
#[must_use]
pub fn line_break_between(before_before: Option<char>, before: char, after: char) -> bool {
    const LONGEST: usize = 3 * 4;
    let mut text = [0; LONGEST];
    let mut end = 0;
    let mut start_of_after = 0;
    for character in before_before.into_iter().chain([before, after]) {
        start_of_after = end;
        end += character.encode_utf8(&mut text[end..]).len();
    }
    // The first characters of well-formed text are well formed.
    line_segmenter()
        .segment_utf8(&text[..end])
        .any(|boundary| boundary == start_of_after)
}

/// Whether painted text ends its line at `character`, however wide its box is.
///
/// These are the characters Parley ends a line at. A vertical tab, a form feed and
/// U+0085 are not among them: a line may end after one, and need not.
#[must_use]
pub fn is_line_break(character: char) -> bool {
    matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The start of the line that holds byte `at`: just past the last LF before
/// it, or `0`. Always a grapheme and a word boundary.
fn line_start(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())]
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |lf| lf + 1)
}

/// The boundaries of `text` that `boundaries`, a segmentation by UAX #29, finds, and one on each
/// side of every U+FFFC.
///
/// No segment of words or graphemes holds two of them, since both rules break between two, so
/// a segment is cut around the one it holds.
fn around_object_replacements<'t>(
    text: &'t str,
    mut boundaries: impl Iterator<Item = usize> + 't,
) -> impl Iterator<Item = usize> + 't {
    let mut start = 0;
    // The end of a segment that is cut, and the cut that is still to come.
    let mut later = (None, None);
    std::iter::from_fn(move || {
        if let Some(cut) = later.0.take().or_else(|| later.1.take()) {
            return Some(cut);
        }
        let end = boundaries.next()?;
        let segment = &text[start..end];
        let found = (segment.len() > OBJECT_REPLACEMENT.len_utf8())
            .then(|| segment.find(OBJECT_REPLACEMENT))
            .flatten();
        let Some(found) = found else {
            start = end;
            return Some(end);
        };
        let object = start + found;
        let past = object + OBJECT_REPLACEMENT.len_utf8();
        let first = if found > 0 {
            later.0 = Some(past);
            object
        } else {
            past
        };
        if past < end {
            later.1 = Some(end);
        }
        start = end;
        Some(first)
    })
}

/// The grapheme boundaries of `text` from `from`, a boundary, as offsets
/// into `text`.
fn grapheme_boundaries_from(text: &str, from: usize) -> impl Iterator<Item = usize> + '_ {
    let text = &text[from..];
    around_object_replacements(text, grapheme_segmenter().segment_str(text))
        .map(move |boundary| from + boundary)
}

/// The grapheme boundary before `offset`: the start of the extended grapheme
/// cluster that ends at, or holds, `offset`. `0` at the start.
///
/// `offset` is clamped to the text and need not be a boundary, or even a
/// `char` boundary: inside a cluster it answers that cluster's start.
#[must_use]
pub fn previous_grapheme_boundary(text: &str, offset: usize) -> usize {
    let bytes = text.as_bytes();
    let offset = offset.min(bytes.len());
    if offset == 0 {
        return 0;
    }
    let prev = bytes[offset - 1];
    if prev < 0x80 && (offset == bytes.len() || bytes[offset] < 0x80) {
        if offset < bytes.len() && (prev, bytes[offset]) == (b'\r', b'\n') {
            return offset - 1;
        }
        if offset == 1 {
            return 0;
        }
        let before_prev = bytes[offset - 2];
        if before_prev < 0x80 {
            return if (before_prev, prev) == (b'\r', b'\n') {
                offset - 2
            } else {
                offset - 1
            };
        }
    }
    let from = line_start(text, offset - 1);
    grapheme_boundaries_from(text, from)
        .take_while(|&boundary| boundary < offset)
        .last()
        .unwrap_or(from)
}

/// The grapheme boundary after `offset`: the end of the extended grapheme
/// cluster that starts at, or holds, `offset`. The text's length at its end.
///
/// `offset` is clamped to the text and need not be a boundary, or even a
/// `char` boundary: inside a cluster it answers that cluster's end.
#[must_use]
pub fn next_grapheme_boundary(text: &str, offset: usize) -> usize {
    let bytes = text.as_bytes();
    let offset = offset.min(bytes.len());
    if offset == bytes.len() {
        return offset;
    }
    let curr = bytes[offset];
    if curr < 0x80 && (offset == 0 || bytes[offset - 1] < 0x80) {
        if offset > 0 && (bytes[offset - 1], curr) == (b'\r', b'\n') {
            return offset + 1;
        }
        if offset + 1 == bytes.len() {
            return bytes.len();
        }
        let after = bytes[offset + 1];
        if after < 0x80 {
            return if (curr, after) == (b'\r', b'\n') {
                offset + 2
            } else {
                offset + 1
            };
        }
    }
    grapheme_boundaries_from(text, line_start(text, offset))
        .find(|&boundary| boundary > offset)
        .unwrap_or(bytes.len())
}

/// Whether `offset` is an extended grapheme cluster boundary of `text`: its
/// start, its end, or between two clusters. An offset past the end is not.
#[must_use]
pub fn is_grapheme_boundary(text: &str, offset: usize) -> bool {
    let bytes = text.as_bytes();
    if offset == 0 || offset == bytes.len() {
        return true;
    }
    if offset > bytes.len() {
        return false;
    }
    let (prev, curr) = (bytes[offset - 1], bytes[offset]);
    // UAX #29 over ASCII (0x00..=0x7F): no ASCII scalar is Prepend, Extend, ZWJ,
    // SpacingMark, Regional_Indicator, Hangul, Extended_Pictographic or InCB=Consonant,
    // and none is U+FFFC, so every adjacent ASCII pair breaks except CR × LF (GB3).
    if prev < 0x80 && curr < 0x80 {
        return (prev, curr) != (b'\r', b'\n');
    }
    let from = line_start(text, offset);
    from == offset
        || grapheme_boundaries_from(text, from).find(|&boundary| boundary >= offset) == Some(offset)
}

/// The grapheme boundary at or before `offset`: `offset` itself when it is
/// one, else the start of the cluster that holds it, so a selection end
/// stored against an older text splits no user-perceived character of the
/// current one.
///
/// `offset` is clamped to the text and need not be a `char` boundary.
#[must_use]
pub fn grapheme_floor(text: &str, offset: usize) -> usize {
    let bytes = text.as_bytes();
    let offset = offset.min(bytes.len());
    if offset == 0 || offset == bytes.len() {
        return offset;
    }
    let (prev, curr) = (bytes[offset - 1], bytes[offset]);
    if prev < 0x80 && curr < 0x80 {
        return if (prev, curr) == (b'\r', b'\n') {
            offset - 1
        } else {
            offset
        };
    }
    let from = line_start(text, offset);
    if from == offset {
        return offset;
    }
    let mut before = from;
    for boundary in grapheme_boundaries_from(text, from) {
        match boundary.cmp(&offset) {
            std::cmp::Ordering::Less => before = boundary,
            std::cmp::Ordering::Equal => return offset,
            std::cmp::Ordering::Greater => return before,
        }
    }
    before
}

/// The byte range of each extended grapheme cluster of `text`, in order.
pub fn graphemes(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    pairs(grapheme_boundaries_from(text, 0))
}

/// One UAX #29 word segment: a word, a run of whitespace, or a punctuation
/// character, as [`word_segments`] yields them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct WordSegment {
    /// Byte offset of the segment's start.
    pub start: usize,
    /// Byte offset just past the segment's end.
    pub end: usize,
    /// Whether every character of the segment is whitespace (a line break
    /// included).
    pub whitespace: bool,
}

/// `text`'s UAX #29 word segments, in order, covering the whole text.
///
/// A run of horizontal whitespace is one segment, and so is each line
/// break; a word stays one segment across an apostrophe (`don't`) and from
/// letters into digits (`foo123`).
pub fn word_segments(text: &str) -> impl Iterator<Item = WordSegment> + '_ {
    word_segments_at(text, 0)
}

/// `text`'s word segments from the start of the line that holds byte `at`
/// (just past the last LF before it, or `0`): the same segments
/// [`word_segments`] yields from there on.
///
/// For a query near `at` that should cost the length of its line, not of the
/// text: the segments before that line cannot change these.
pub fn word_segments_from(text: &str, at: usize) -> impl Iterator<Item = WordSegment> + '_ {
    word_segments_at(text, line_start(text, at))
}

fn word_segments_at(text: &str, from: usize) -> impl Iterator<Item = WordSegment> + '_ {
    let rest = &text[from..];
    let words = Words::of_this_build().boundaries(rest);
    let boundaries = around_object_replacements(rest, words);
    pairs(boundaries).map(move |range| {
        let (start, end) = (from + range.start, from + range.end);
        WordSegment {
            start,
            end,
            whitespace: text[start..end].chars().all(char::is_whitespace),
        }
    })
}

/// The start of each word segment of `text` that is not whitespace, in
/// order: the stops a caret moving word by word lands on, and the word starts
/// a text field publishes to assistive technology. Punctuation is a segment
/// of its own, so it is a stop too.
pub fn word_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    word_segments(text)
        .filter(|segment| !segment.whitespace)
        .map(|segment| segment.start)
}

/// The first of [`word_starts`] after `offset`, or the text's length when
/// none remains. `offset` is clamped to the text and rounded forward to a
/// `char` boundary.
///
/// Streamed from the line that holds `offset`: a word-wise caret step costs
/// the length of that line, not of the text.
#[must_use]
pub fn next_word_start(text: &str, offset: usize) -> usize {
    let total = text.len();
    if offset >= total {
        return total;
    }
    let offset = text.ceil_char_boundary(offset);
    word_segments_from(text, offset)
        .find(|segment| !segment.whitespace && segment.start > offset)
        .map_or(total, |segment| segment.start)
}

/// The last of [`word_starts`] before `offset`, or `0` when there is none.
/// `offset` is clamped to the text and rounded forward to a `char` boundary.
///
/// The segmenter walks forward only, so each pass scans one line forward, up
/// to the bound, and a pass that finds no word moves to the line before: the
/// cost is the lines walked back over, and nothing is collected.
#[must_use]
pub fn previous_word_start(text: &str, offset: usize) -> usize {
    previous_start_of(text, offset, |segment| !segment.whitespace)
}

/// The end of the first word with a letter or a digit that ends after
/// `offset`, or the text's length when none does: where a caret moving word
/// by word stops on macOS and iOS. Unlike for [`word_starts`], punctuation is
/// no word and is passed over with the whitespace. `offset` is clamped to the
/// text and rounded forward to a `char` boundary. Costs what
/// [`next_word_start`] does.
#[must_use]
pub fn next_lettered_word_end(text: &str, offset: usize) -> usize {
    let total = text.len();
    if offset >= total {
        return total;
    }
    let offset = text.ceil_char_boundary(offset);
    word_segments_from(text, offset)
        .find(|segment| segment.end > offset && is_lettered(text, segment))
        .map_or(total, |segment| segment.end)
}

/// The start of the last word with a letter or a digit that starts before
/// `offset`, or `0` when none does: [`next_lettered_word_end`] the other way,
/// at the cost of [`previous_word_start`].
#[must_use]
pub fn previous_lettered_word_start(text: &str, offset: usize) -> usize {
    previous_start_of(text, offset, |segment| is_lettered(text, segment))
}

fn is_lettered(text: &str, segment: &WordSegment) -> bool {
    text[segment.start..segment.end].contains(char::is_alphanumeric)
}

/// The start of the last segment before `offset` that `is_word` takes.
fn previous_start_of(text: &str, offset: usize, is_word: impl Fn(&WordSegment) -> bool) -> usize {
    let mut bound = text.ceil_char_boundary(offset.min(text.len()));
    while bound > 0 {
        let mut line_start = bound;
        let mut word = None;
        for segment in
            word_segments_from(text, bound - 1).take_while(|segment| segment.start < bound)
        {
            line_start = line_start.min(segment.start);
            if is_word(&segment) {
                word = Some(segment.start);
            }
        }
        if let Some(start) = word {
            return start;
        }
        bound = line_start;
    }
    0
}
/// Consecutive boundaries as ranges: `[0, 3, 5]` gives `0..3` and `3..5`.
fn pairs(mut boundaries: impl Iterator<Item = usize>) -> impl Iterator<Item = Range<usize>> {
    let mut start = boundaries.next();
    std::iter::from_fn(move || {
        let end = boundaries.next()?;
        let range = start?..end;
        start = Some(end);
        Some(range)
    })
}

/// The grapheme boundaries around `offset` in `text`: `(before, after)`,
/// equal when `offset` is itself a boundary. `offset` is clamped to the text.
pub(crate) fn grapheme_bounds(text: &str, offset: usize) -> (usize, usize) {
    let bytes = text.as_bytes();
    let offset = offset.min(bytes.len());
    if offset == 0 || offset == bytes.len() {
        return (offset, offset);
    }
    let (prev, curr) = (bytes[offset - 1], bytes[offset]);
    if prev < 0x80 && curr < 0x80 {
        return if (prev, curr) == (b'\r', b'\n') {
            (offset - 1, offset + 1)
        } else {
            (offset, offset)
        };
    }
    let from = line_start(text, offset);
    if from == offset {
        return (offset, offset);
    }
    let mut before = from;
    for boundary in grapheme_boundaries_from(text, from) {
        match boundary.cmp(&offset) {
            std::cmp::Ordering::Less => before = boundary,
            std::cmp::Ordering::Equal => return (offset, offset),
            std::cmp::Ordering::Greater => return (before, boundary),
        }
    }
    (before, bytes.len())
}

/// The word segment at `offset` in `text`, as `(start, end)`.
///
/// `offset` is clamped to the text and snapped down to a char boundary. A line
/// break belongs to no word: at the start of a line the segment after `offset`
/// answers, never the break before it, and an empty line answers
/// `(offset, offset)`. Elsewhere, where `offset` sits between two segments:
///
/// - one side whitespace, the other not: the non-whitespace side, whichever
///   side it is on, so a caret right after a word (`"café "` at the space)
///   answers the word just typed and one right before a word (`"foo bar"`
///   at `b`) answers the word about to be typed into;
/// - both sides non-whitespace (`"(foo"` at `(`/`f`, or two CJK characters,
///   each its own segment where the build has no dictionary): the following segment, so
///   a double-tap on the second character of a CJK run selects it.
pub(crate) fn word_at(text: &str, offset: usize) -> (usize, usize) {
    let total = text.len();
    let offset = text.floor_char_boundary(offset);
    let starts_line = text[..offset].chars().next_back().is_none_or(is_line_break);
    if starts_line && text[offset..].chars().next().is_none_or(is_line_break) {
        return (offset, offset);
    }
    if offset == 0 {
        return word_segments(text)
            .next()
            .map_or((total, total), |segment| (segment.start, segment.end));
    }
    let (mut preceding, mut following, mut holding) = (None, None, None);
    for segment in word_segments_from(text, offset - 1) {
        if segment.start > offset {
            break;
        }
        if segment.end == offset {
            preceding = Some(segment);
        } else if segment.start == offset {
            following = Some(segment);
        } else if segment.start < offset && offset < segment.end {
            holding = Some(segment);
        }
    }
    let chosen = match (preceding, following) {
        (Some(_), Some(after)) if starts_line || !after.whitespace => Some(after),
        (Some(before), _) => Some(before),
        (None, Some(after)) => Some(after),
        (None, None) => holding,
    };
    chosen.map_or((total, total), |segment| (segment.start, segment.end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_unicode_grapheme_fast_paths_match_uax29_at_every_byte() {
        let corpus = [
            "",
            "a",
            "hello, world!",
            "\r\n",
            "a\r\nb\nc\rd\r\n",
            "ae\u{0301}i\u{0302}\u{0323}o",
            "\n\u{0301}after_lf_mark",
            "\r\u{0301}after_cr_mark",
            "x\u{FFFC}\u{0301}y\u{0600}\u{FFFC}z",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466} family",
            "\u{1F1FA}\u{1F1F8}\u{1F1EF}\u{1F1F5} flags",
            "\u{1100}\u{1161}\u{11A8} hangul",
            "\u{0915}\u{094D}\u{0937} conjunct",
            "ภาษาไทย \u{0645}\u{0631}\u{062D}\u{0628}\u{0627}",
        ];
        for text in corpus {
            let mut boundaries = vec![0usize];
            boundaries.extend(grapheme_boundaries_from(text, 0));
            for offset in 0..=text.len() + 2 {
                let clamped = offset.min(text.len());
                let expected_is = offset <= text.len() && boundaries.binary_search(&offset).is_ok();
                assert_eq!(
                    is_grapheme_boundary(text, offset),
                    expected_is,
                    "is_grapheme_boundary({text:?}, {offset})"
                );

                let expected_prev = if clamped == 0 {
                    0
                } else {
                    *boundaries
                        .iter()
                        .rfind(|&&b| b < clamped)
                        .expect("0 is in boundaries")
                };
                assert_eq!(
                    previous_grapheme_boundary(text, offset),
                    expected_prev,
                    "previous_grapheme_boundary({text:?}, {offset})"
                );

                let expected_next = if clamped == text.len() {
                    text.len()
                } else {
                    *boundaries
                        .iter()
                        .find(|&&b| b > clamped)
                        .expect("text.len() is in boundaries")
                };
                assert_eq!(
                    next_grapheme_boundary(text, offset),
                    expected_next,
                    "next_grapheme_boundary({text:?}, {offset})"
                );

                let expected_floor = if boundaries.binary_search(&clamped).is_ok() {
                    clamped
                } else {
                    expected_prev
                };
                assert_eq!(
                    grapheme_floor(text, offset),
                    expected_floor,
                    "grapheme_floor({text:?}, {offset})"
                );

                let expected_bounds = if boundaries.binary_search(&clamped).is_ok() {
                    (clamped, clamped)
                } else {
                    (expected_prev, expected_next)
                };
                assert_eq!(
                    grapheme_bounds(text, offset),
                    expected_bounds,
                    "grapheme_bounds({text:?}, {offset})"
                );
            }
        }
    }
}
