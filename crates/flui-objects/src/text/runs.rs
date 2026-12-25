//! Laid-out text as runs for assistive technology (ADR-0204 §2): one run per
//! stretch of one direction on one line, cut where AccessKit's limits
//! require, with the word starts the caret steps between. Built the same way
//! for a field and for selectable static text (ADR-0214 §2).

use std::ops::Range;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect};
use flui_painting::text_boundaries::word_starts;
use flui_painting::typography::{TextCharacter, TextLineLayout, TextLineRun};
use flui_semantics::{MAX_RUN_CHARACTERS, TextRun, TextRunError, TextRunParts};

/// The most bytes one character of a run may hold: AccessKit counts a
/// character's length in a `u8`, so a longer cluster is published as pieces.
const MAX_CHARACTER_BYTES: usize = u8::MAX as usize;

/// One published character: its bytes of the text and its horizontal span.
struct Piece {
    range: Range<usize>,
    left: f64,
    right: f64,
}

/// Lines of a text as one layout describes them: counted from their own first
/// byte, line and top.
#[derive(Clone, Copy)]
pub(crate) struct LaidLines<'a> {
    /// The text the lines hold.
    pub(crate) text: &'a str,
    pub(crate) lines: &'a [TextLineLayout],
    /// The byte of the whole text that `text` starts at.
    pub(crate) start: usize,
    /// The line of the whole text that `lines` start at.
    pub(crate) first_line: usize,
}

/// Adds the runs of `laid`, laid out in `direction`, to `runs`, moved back by what
/// their text is scrolled by, `scroll`. An empty line publishes one empty run,
/// bounded by `empty_rect` of its start in the whole text and the line itself,
/// where the caret on it sits. No run crosses a byte of `cuts` (sorted, of the
/// whole text), such as a link's edge.
pub(crate) fn text_runs(
    runs: &mut Vec<TextRun>,
    laid: LaidLines<'_>,
    direction: TextDirection,
    scroll: Offset,
    empty_rect: impl Fn(usize, &TextLineLayout) -> Rect,
    cuts: &[usize],
) -> Result<(), TextRunError> {
    let words: Vec<usize> = word_starts(laid.text).collect();
    for (line, layout) in (laid.first_line..).zip(laid.lines) {
        if layout.runs.is_empty() {
            let start = laid.start + layout.start;
            let rect = empty_rect(start, layout);
            runs.push(TextRun::try_new(TextRunParts::new(
                "", start, line, direction, rect,
            ))?);
        }
        for run in &layout.runs {
            let pieces = pieces(laid.text, run);
            for chunk in groups(&pieces, laid.start, cuts) {
                runs.push(text_run(
                    laid,
                    chunk,
                    line,
                    run.direction,
                    (layout.top, layout.bottom),
                    scroll,
                    &words,
                )?);
            }
        }
    }
    Ok(())
}

/// `pieces`, of a text that starts at byte `start` of the whole one, cut into runs
/// of at most [`MAX_RUN_CHARACTERS`] characters and at every byte of `cuts`
/// (sorted), so no run crosses one.
fn groups<'a>(pieces: &'a [Piece], start: usize, cuts: &[usize]) -> Vec<&'a [Piece]> {
    let mut groups = Vec::new();
    let mut from = 0;
    for (index, piece) in pieces.iter().enumerate() {
        let full = index - from == MAX_RUN_CHARACTERS;
        let cut = index > from && cuts.binary_search(&(start + piece.range.start)).is_ok();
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
fn text_run(
    laid: LaidLines<'_>,
    pieces: &[Piece],
    line: usize,
    direction: TextDirection,
    (top, bottom): (f64, f64),
    scroll: Offset,
    words: &[usize],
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
    let rect = Rect::from_ltrb(left, top, right, bottom).translate_offset(-scroll);
    let text = &laid.text[start..end];
    let mut parts = TextRunParts::new(text, laid.start + start, line, direction, rect);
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
        if words.binary_search(&piece.range.start).is_ok() {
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
fn pieces(text: &str, run: &TextLineRun) -> Vec<Piece> {
    let rtl = run.direction == TextDirection::Rtl;
    let mut pieces = Vec::with_capacity(run.characters.len());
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
    pieces
}
