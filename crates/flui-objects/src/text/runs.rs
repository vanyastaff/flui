//! Laid-out text as runs for assistive technology (ADR-0204 §2): one run per
//! stretch of one direction on one line, cut where AccessKit's limits
//! require, with the word starts the caret steps between. Built the same way
//! for a field and for selectable static text (ADR-0214 §2).

use std::iter::Peekable;
use std::ops::Range;

use flui_foundation::TextDirection;
use flui_foundation::geometry::Rect;
use flui_painting::text_boundaries::word_starts;
use flui_painting::typography::{TextCharacter, TextLineLayout, TextLineRun};
use flui_semantics::{MAX_RUN_CHARACTERS, TextBlock, TextRun, TextRunError, TextRunParts};
use smallvec::SmallVec;

/// The most bytes one character of a run may hold: AccessKit counts a
/// character's length in a `u8`, so a longer cluster is published as pieces.
const MAX_CHARACTER_BYTES: usize = u8::MAX as usize;

/// One published character: its bytes of the text and its horizontal span.
struct Piece {
    range: Range<usize>,
    left: f64,
    right: f64,
}

/// The runs of `lines`, which hold `text`, laid out in `direction`, counted from the first byte,
/// the first line and the origin of the lines. An empty line publishes one empty run, bounded by
/// `empty_rect` of its first byte and the line itself, where the caret on it sits. No run crosses a
/// byte of `cuts` (sorted), such as a link's edge.
pub(crate) fn text_block(
    text: &str,
    lines: &[TextLineLayout],
    direction: TextDirection,
    empty_rect: impl Fn(usize, &TextLineLayout) -> Rect,
    cuts: &[usize],
) -> Result<TextBlock, TextRunError> {
    let mut words = word_starts(text).peekable();
    let mut runs = Vec::with_capacity(lines.len());
    let mut piece_buf = Vec::new();
    for (line, layout) in lines.iter().enumerate() {
        if layout.runs.is_empty() {
            let start = layout.start;
            let rect = empty_rect(start, layout);
            runs.push(TextRun::try_new(TextRunParts::new(
                "", start, line, direction, rect,
            ))?);
        }
        for run in &layout.runs {
            fill_pieces(text, run, &mut piece_buf);
            for chunk in groups(&piece_buf, cuts) {
                runs.push(text_run(
                    text,
                    chunk,
                    line,
                    run.direction,
                    (layout.top, layout.bottom),
                    &mut words,
                )?);
            }
        }
    }
    TextBlock::try_new(runs)
}

/// `pieces` cut into runs
/// of at most [`MAX_RUN_CHARACTERS`] characters and at every byte of `cuts`
/// (sorted), so no run crosses one.
fn groups<'a>(pieces: &'a [Piece], cuts: &[usize]) -> SmallVec<[&'a [Piece]; 4]> {
    let mut groups = SmallVec::new();
    let mut from = 0;
    for (index, piece) in pieces.iter().enumerate() {
        let full = index - from == MAX_RUN_CHARACTERS;
        let cut = index > from && cuts.binary_search(&piece.range.start).is_ok();
        if full || cut {
            groups.push(&pieces[from..index]);
            from = index;
        }
    }
    if from < pieces.len() {
        groups.push(&pieces[from..]);
    }
    groups
}
/// The run of `pieces`, contiguous and in logical order, on `line`.
fn text_run<I: Iterator<Item = usize>>(
    text: &str,
    pieces: &[Piece],
    line: usize,
    direction: TextDirection,
    (top, bottom): (f64, f64),
    words: &mut Peekable<I>,
) -> Result<TextRun, TextRunError> {
    let start = pieces.first().map_or(0, |piece| piece.range.start);
    let end = pieces.last().map_or(start, |piece| piece.range.end);
    let left = pieces
        .iter()
        .map(|piece| piece.left)
        .fold(f64::INFINITY, f64::min);
    let right = pieces
        .iter()
        .map(|piece| piece.right)
        .fold(f64::NEG_INFINITY, f64::max);
    let rect = Rect::from_ltrb(left, top, right, bottom);
    let text = &text[start..end];
    let mut parts = TextRunParts::new(text, start, line, direction, rect);
    parts.character_lengths.reserve_exact(pieces.len());
    parts.character_positions.reserve_exact(pieces.len());
    parts.character_widths.reserve_exact(pieces.len());
    for (index, piece) in pieces.iter().enumerate() {
        parts.character_lengths.push(
            u8::try_from(piece.range.len()).expect("BUG: pieces are cut to at most u8::MAX bytes"),
        );
        let offset = if direction == TextDirection::Rtl {
            right - piece.right
        } else {
            piece.left - left
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "AccessKit stores character geometry as f32"
        )]
        {
            parts.character_positions.push(offset as f32);
            parts
                .character_widths
                .push((piece.right - piece.left) as f32);
        }
        while words.peek().is_some_and(|&word| word < piece.range.start) {
            words.next();
        }
        if words.peek() == Some(&piece.range.start) {
            words.next();
            parts
                .word_starts
                .push(u8::try_from(index).expect("BUG: a run holds at most 256 characters"));
        }
    }
    TextRun::try_new(parts)
}
/// `run`'s characters as published: a cluster longer than
/// [`MAX_CHARACTER_BYTES`] is cut at `char` boundaries into pieces that
/// share its span in proportion to their bytes.
fn fill_pieces(text: &str, run: &TextLineRun, pieces: &mut Vec<Piece>) {
    pieces.clear();
    pieces.reserve(run.characters.len());
    let rtl = run.direction == TextDirection::Rtl;
    for character in &run.characters {
        let TextCharacter {
            range, left, right, ..
        } = character;
        let mut start = range.start;
        while start < range.end {
            let end = if range.end - start <= MAX_CHARACTER_BYTES {
                range.end
            } else {
                text.floor_char_boundary(start + MAX_CHARACTER_BYTES)
            };
            // The slice of the span in proportion to the bytes before it.
            #[expect(
                clippy::cast_precision_loss,
                reason = "byte counts within one cluster are small"
            )]
            let at = |byte: usize| (byte - range.start) as f64 / range.len() as f64;
            let width = right - left;
            let (from, to) = if rtl {
                (right - width * at(end), right - width * at(start))
            } else {
                (left + width * at(start), left + width * at(end))
            };
            pieces.push(Piece {
                range: start..end,
                left: from,
                right: to,
            });
            start = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_foundation::geometry::Offset;
    use flui_painting::{
        FontCollection, TextContext, TextPainter,
        typography::{TextSpan, TextStyle},
    };
    use flui_semantics::TextContent;

    #[test]
    fn streaming_word_starts_match_binary_search_across_bidi_and_cuts() {
        let text = "Hello שלום world 👨‍👩‍👧‍👦 next";
        let expected_words: Vec<usize> = word_starts(text).collect();

        let fonts = FontCollection::new();
        let mut text_ctx = TextContext::new(&fonts);
        let mut painter = TextPainter::new()
            .with_text(TextSpan::new(text).with_style(TextStyle::new().with_font_size(14.0)))
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(&mut text_ctx, 0.0, 120.0)
            .expect("valid layout");

        let cut = text.find("שלום").expect("hebrew offset");
        let block = text_block(
            text,
            painter.line_layouts(),
            TextDirection::Ltr,
            |_, _| Rect::ZERO,
            &[cut],
        )
        .expect("valid text block");
        let content = TextContent::of_blocks([(block, Offset::ZERO)]).expect("valid content");

        let mut streamed_bytes = Vec::new();
        for run in content.runs() {
            let run_text = run.text();
            let base = run.byte_range().start;
            let lengths = run.character_lengths();
            for &word_char_idx in run.word_starts() {
                let byte_in_run: usize = lengths[..usize::from(word_char_idx)]
                    .iter()
                    .map(|&len| usize::from(len))
                    .sum();
                assert!(run_text.is_char_boundary(byte_in_run));
                streamed_bytes.push(base + byte_in_run);
            }
        }
        assert_eq!(streamed_bytes, expected_words);
    }
}
