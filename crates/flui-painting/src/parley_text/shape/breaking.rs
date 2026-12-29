//! Breaking a shaped text into lines, and the lines a paragraph keeps of them.

use std::num::NonZeroUsize;

use parley::{Alignment, AlignmentOptions, Layout};

use super::hyphen::fit_hyphens;
use super::{ParagraphSpec, Unpainted};
use crate::parley_text::line_ends::lines_reach;
use crate::parley_text::shape_cache::Shaping;
use crate::parley_text::stable_widths::StableWidths;
use crate::text_boundaries::is_line_break;
use crate::typography::TextAlign;

/// The width lines break at under `max_width`, as Parley takes it.
pub(super) fn break_width(max_width: Option<f32>) -> f32 {
    max_width.unwrap_or(f32::MAX)
}

/// The lines a paragraph keeps at most; no limit where it is asked for none of them.
pub(super) fn line_limit(max_lines: Option<usize>) -> Option<NonZeroUsize> {
    max_lines.and_then(NonZeroUsize::new)
}

/// Where `text[..end]` ends without the hard breaks it ends with.
pub(super) fn trim_hard_breaks(text: &str, end: usize) -> usize {
    text[..end].trim_end_matches(is_line_break).len()
}

/// The alignment that places `spec`'s lines by the width of its box, or `None`
/// when that width places none of them, whatever it is.
pub(super) fn placing_alignment(
    layout: &Layout<Unpainted>,
    spec: &ParagraphSpec<'_>,
) -> Option<Alignment> {
    let alignment = match spec.text_align.resolve(spec.direction) {
        TextAlign::Left | TextAlign::Start => Alignment::Left,
        TextAlign::Right | TextAlign::End => Alignment::Right,
        TextAlign::Center => Alignment::Center,
        TextAlign::Justify => Alignment::Justify,
    };
    // A left-aligned line of an LTR paragraph sits at its indent whatever width it is
    // aligned in (Parley's `alignment::align`), and the breaking that shaped it aligned it
    // to `Start`, which is `Left` there: breaking again would move nothing. The base
    // direction is the spec's, which `shape_spans` sets.
    (alignment != Alignment::Left || layout.is_rtl()).then_some(alignment)
}

/// How long Parley may take a line of a layout broken at `width` but for those after the first
/// `above`, which run to their hard breaks: it refuses a line longer than the layout.
pub(in crate::parley_text) fn longest_line(width: f32, above: usize) -> f32 {
    if above == usize::MAX {
        width
    } else {
        f32::INFINITY
    }
}

/// Breaks `layout`, a layout of `text`, at `width`, but for the lines after the first `above`,
/// which end at hard breaks alone, and has each line `aligned`: how, and in how wide a box.
///
/// The shaped clusters are reused: this repeats line breaking, not shaping.
pub(super) fn break_above(
    layout: &mut Layout<Unpainted>,
    text: &str,
    width: f32,
    above: usize,
    aligned: Option<(Alignment, f32)>,
) {
    break_narrowed(layout, width, above, aligned, &[], &[]);
    fit_hyphens(layout, text, width, above, aligned);
}

/// A line that ends before the end its box gives it.
pub(super) struct NarrowedLine {
    pub(super) index: usize,
    /// The width it may not reach.
    pub(super) reach: f32,
}

/// [`break_above`] of a text with the `narrowed` lines shorter, and with `hyphens`, by line and
/// width, beside the lines they end; both in the order of the lines.
///
/// Parley aligns the lines when the breaker finishes, so the alignment is set first.
pub(super) fn break_narrowed(
    layout: &mut Layout<Unpainted>,
    width: f32,
    above: usize,
    aligned: Option<(Alignment, f32)>,
    narrowed: &[NarrowedLine],
    hyphens: &[(usize, f32)],
) {
    if let Some((alignment, _)) = aligned {
        layout.set_alignment(alignment, AlignmentOptions::default());
    }
    let mut narrowed = narrowed.iter().peekable();
    let mut hyphens = hyphens.iter().peekable();
    let mut breaker = layout.break_lines();
    breaker
        .state_mut()
        .set_layout_max_advance(longest_line(width, above));
    for broken in 0_usize.. {
        let most = if broken >= above {
            f32::MAX
        } else {
            let narrowed = narrowed.next_if(|line| line.index == broken);
            narrowed.map_or(width, |line| line.reach.next_down())
        };
        breaker.state_mut().set_line_max_advance(most);
        if breaker.break_next().is_none() {
            break;
        }
        // Confines Parley's public line-width escape hatch to allocation alignment.
        if let Some((_, box_width)) = aligned {
            let hyphen = hyphens.next_if(|(index, _)| *index == broken);
            breaker.set_prior_line_width(box_width - hyphen.map_or(0.0, |(_, width)| *width));
        }
    }
    breaker.finish();
}

/// How wide a paragraph is whose lines reach `reach` in a box between `min_width` and
/// `box_width` wide: a letter wider than the box it is wrapped in makes it as wide, and a line
/// that is not broken at the box leaves it.
pub(super) fn allocated(min_width: f32, box_width: f32, reach: f32, wraps: bool) -> f32 {
    min_width.max(if wraps { reach } else { reach.min(box_width) })
}

/// The lines a shaping broken for a box keeps.
pub(super) struct Kept {
    pub(super) count: usize,
    /// Whether there are more.
    pub(super) dropped: bool,
    /// How far right the widest of them reaches.
    pub(super) reach: f32,
    /// Where their text ends.
    pub(super) text: usize,
    /// The widths that break the same ones.
    pub(super) stable_widths: StableWidths,
}

impl Kept {
    /// The lines `paragraph` keeps of `shaped`, broken at `width`, as it is at `stable_widths`.
    pub(super) fn of(
        paragraph: &ParagraphSpec<'_>,
        shaped: &Shaping,
        width: f32,
        stable_widths: StableWidths,
        justified: bool,
    ) -> Self {
        let (layout, text) = (shaped.laid_out(), &shaped.text);
        let whole = layout.len();
        let count = line_limit(paragraph.max_lines).map_or(whole, |limit| limit.get().min(whole));
        let last = count.checked_sub(1).and_then(|last| layout.get(last));
        let reach = lines_reach(layout, text, count, width, justified);
        Self {
            count,
            dropped: count < whole,
            reach: reach.width,
            text: match last {
                Some(last) if count < whole => trim_hard_breaks(text, last.text_range().end),
                _ => text.len(),
            },
            stable_widths: if reach.of_box {
                StableWidths::only(width)
            } else {
                stable_widths
            },
        }
    }
}
