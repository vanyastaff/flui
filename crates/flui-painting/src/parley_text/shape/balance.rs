//! Lines of about one length (ADR-0581): broken as in the narrowest box that has no more of them.
//!
//! The width is one of a grid, so that boxes whose lines are as many find the same one,
//! whichever of them the text was laid out in first.

use std::ops::RangeInclusive;

use super::{Hyphenated, break_above};
use crate::parley_text::shape_cache::Shaping;
use crate::parley_text::stable_widths::is_wrapped;
use crate::typography::TextWrap;

/// How many lines a text has that is balanced: the ones of a heading or a caption. Of a longer
/// text a reader sees the last line alone, and a search for it costs what its lines do.
const BALANCED: RangeInclusive<usize> = 2..=10;

/// The distance between two widths that are tried, in logical pixels.
const STEP: f32 = 0.5;

/// Whether a text of `lines` lines that ends them as `wrap` says is balanced; one some of which is
/// `left_out` has no room to give up.
pub(super) fn is_balanced(wrap: TextWrap, lines: usize, left_out: bool) -> bool {
    wrap == TextWrap::Balance && BALANCED.contains(&lines) && !left_out
}

/// The width at which Parley breaks `shaped`, whose lines are the ones of a box `box_width` wide,
/// into balanced ones: for every text, one whose lines sums do not tell included. It leaves
/// `shaped` broken at any width.
///
/// It is `box_width` where hard breaks alone end the lines, and where balanced ones are higher:
/// words of the larger of two sizes that stood on one line part, and each makes its line as high.
pub(super) fn balanced_width(shaped: &mut Shaping, box_width: f32) -> f32 {
    let (text, breaks) = (shaped.text.clone(), shaped.breaks.clone());
    let of = Hyphenated {
        text: &text,
        breaks: &breaks,
    };
    let least = shaped.content_widths().0;
    let layout = shaped.layout_mut();
    if !layout.lines().any(|line| is_wrapped(line.break_reason())) {
        return box_width;
    }
    let (lines, height) = (layout.len(), layout.height());
    let mut balanced_at = |width| {
        break_above(layout, of, width, usize::MAX, None);
        layout.len() == lines
    };
    let width = narrowest_width(box_width, least, &mut balanced_at);
    if !balanced_at(width) || layout.height() > height {
        box_width
    } else {
        width
    }
}

/// The narrowest width from `least`, the one of the widest word, to `box_width` at which
/// `keeps_lines` says the text has as many lines as at `box_width`; that one where no other has.
///
/// A line that ends sooner leaves more to the ones after it, so the widths that keep the lines
/// lie side by side, and halving finds the first.
pub(super) fn narrowest_width(
    box_width: f32,
    least: f32,
    mut keeps_lines: impl FnMut(f32) -> bool,
) -> f32 {
    // Past this many steps an `f32` tells no two of them apart, and no text is as wide.
    if box_width / STEP >= (1_u32 << 23) as f32 {
        return box_width;
    }
    // Both are finite and not negative; a word as wide as that saturates, past the box.
    let (mut low, past) = ((least / STEP).ceil() as u32, (box_width / STEP) as u32);
    let mut high = past + 1;
    while low < high {
        let middle = low + (high - low) / 2;
        if keeps_lines(middle as f32 * STEP) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    if high > past {
        box_width
    } else {
        high as f32 * STEP
    }
}
