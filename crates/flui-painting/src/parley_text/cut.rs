//! Which text of a line an ellipsis stands for (ADR-0503 §3), found by addition.
//!
//! A line that is cut stays the line Parley sets: a range of its clusters is hidden, and
//! an ellipsis stands in its place. The range follows from the advances of the clusters in
//! the order of the text, which no width changes, so a line that is only counted
//! ([`LineEnds`](super::line_ends::LineEnds)) has the cut it has once it is placed.

use std::ops::Range;

use parley::Line;

use super::line_ends::{advance_in_line, hangs, in_text_order};
use super::shape::NoBrush;
use crate::typography::TextOverflow;

/// What a cut hides whole or leaves whole: a cluster, or the clusters one ligature draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Unit {
    /// The byte its text starts at.
    start: u32,
    /// By how much it moves the pen.
    advance: f32,
    /// The style it is shaped in, by its index in the layout: one style has one line box.
    style: u16,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Ink,
    /// White space, which hangs past the end of a line and next to an ellipsis is hidden.
    Blank,
    /// The hard break a line ends with.
    Break,
}

impl Unit {
    pub(super) fn start(&self) -> usize {
        self.start as usize
    }

    pub(super) fn style(&self) -> u16 {
        self.style
    }

    pub(super) fn is_break(&self) -> bool {
        self.kind == Kind::Break
    }
}

/// Adds the units of `line`, a line of `text`, to `units`.
pub(super) fn units_of(line: &Line<'_, NoBrush>, text: &str, units: &mut Vec<Unit>) {
    for cluster in in_text_order(line) {
        let range = cluster.text_range();
        if cluster.is_ligature_continuation() && !units.is_empty() {
            continue;
        }
        let kind = if cluster.is_hard_line_break() {
            Kind::Break
        } else if text
            .get(range.clone())
            .is_some_and(|text| text.chars().all(hangs))
        {
            Kind::Blank
        } else {
            Kind::Ink
        };
        units.push(Unit {
            start: u32::try_from(range.start).unwrap_or(u32::MAX),
            advance: advance_in_line(&cluster),
            style: cluster.style_index(),
            kind,
        });
    }
}

/// The lines `units` make where only a hard break ends one. The text after the last break is
/// one of them, though it holds nothing.
pub(super) fn hard_lines(units: &[Unit]) -> impl Iterator<Item = &[Unit]> {
    let mut rest = Some(units);
    std::iter::from_fn(move || {
        let units = rest?;
        let end = units.iter().position(Unit::is_break);
        let (line, after) = units.split_at(end.map_or(units.len(), |at| at + 1));
        rest = end.map(|_| after);
        Some(line)
    })
}

/// What a line shows in a box.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FittedLine {
    /// The units an ellipsis stands for, by their index in the line; `None` where the line
    /// is shown whole.
    pub(super) hidden: Option<Range<usize>>,
    /// How wide what is shown is, the ellipsis included. The white space that ends the line
    /// counts as far as it fits, and not at all in a line that is cut.
    pub(super) shown: f32,
    /// How far that white space hangs past it.
    pub(super) hang: f32,
    /// The least width that shows as much.
    pub(super) least: f32,
    /// The least one that shows more.
    pub(super) more: f32,
}

/// What `line` shows in a box `width` wide, beside an ellipsis `ellipsis` wide where it is
/// cut as `overflow` says. With text `below` it that is left out, it is cut at its end
/// whether or not it fits. `sum` is what Parley adds the line up to with its white space, where a layout
/// holds it: clusters of several glyphs are not added up again as it does.
///
/// What is kept grows from nothing by one unit after the other, in an order the width has no
/// say in, so a wider box never takes back what a narrower one shows. A box as wide as what is
/// shown shows the same, unless a unit of it moves the pen back.
pub(super) fn fit(
    line: &[Unit],
    sum: Option<f32>,
    width: f32,
    ellipsis: f32,
    overflow: TextOverflow,
    below: bool,
) -> FittedLine {
    // The break that ends a line may move the pen, and no text ends there.
    let sum = sum.filter(|_| {
        line.last()
            .is_none_or(|end| !end.is_break() || end.advance == 0.0)
    });
    let line = match line {
        [line @ .., end] if end.is_break() => line,
        line => line,
    };
    let is_ink = |unit: &Unit| unit.kind == Kind::Ink;
    let add = |pen: f32, units: &[Unit]| units.iter().fold(pen, |pen, unit| pen + unit.advance);
    // Where the text of the line ends, but for the white space it ends with.
    let end = line.iter().rposition(is_ink).map_or(0, |last| last + 1);
    let whole = match sum {
        Some(sum) if end == line.len() => sum,
        _ => add(0.0, &line[..end]),
    };
    let with_blanks = sum.unwrap_or_else(|| add(whole, &line[end..]));
    if !below && whole <= width {
        let shown = with_blanks.min(width).max(whole);
        let all = with_blanks <= width;
        return FittedLine {
            hidden: None,
            shown,
            hang: with_blanks - shown,
            // White space may move the pen back into a box the text before it does not fit.
            least: if all { shown } else { width },
            more: if all { f32::INFINITY } else { width.next_up() },
        };
    }
    let overflow = if below {
        TextOverflow::Ellipsis
    } else {
        overflow
    };
    // The units before `head` and those from `tail` on are kept.
    let (mut head, mut tail) = (0, end);
    let (mut before, mut after) = (0.0_f32, 0.0_f32);
    // A unit that moves the pen back is kept by a box that has room for the one before it.
    let mut least = 0.0_f32;
    let more = loop {
        let at_start = match overflow {
            TextOverflow::StartEllipsis => false,
            TextOverflow::MiddleEllipsis => before <= after,
            _ => true,
        };
        let hidden = &line[head..tail];
        let next = if at_start {
            hidden.iter().position(is_ink).map(|at| {
                let to = head + at + 1;
                (to, tail, add(before, &line[head..to]), after)
            })
        } else {
            hidden.iter().rposition(is_ink).map(|at| {
                let from = head + at;
                let pen = line[from..tail]
                    .iter()
                    .rfold(after, |pen, unit| pen + unit.advance);
                (head, from, before, pen)
            })
        };
        let Some((next_head, next_tail, next_before, next_after)) = next else {
            break f32::INFINITY;
        };
        // Beside an ellipsis something is hidden, however the sums round.
        if !below && !line[next_head..next_tail].iter().any(is_ink) {
            break whole;
        }
        let shown = next_before + next_after + ellipsis;
        if shown > width {
            break if below { shown } else { shown.min(whole) };
        }
        least = least.max(shown);
        (head, tail, before, after) = (next_head, next_tail, next_before, next_after);
    };
    let shown = before + after + ellipsis;
    // The white space that ends the line is next to the ellipsis where that ends it.
    let (tail, hang) = if tail == end {
        (line.len(), 0.0)
    } else {
        (tail, with_blanks - whole)
    };
    FittedLine {
        hidden: Some(head..tail),
        shown,
        hang,
        least,
        more,
    }
}
