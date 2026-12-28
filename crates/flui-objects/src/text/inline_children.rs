//! What a text object does with the children its text embeds, the same in a paragraph and in a
//! field: what a child is measured under, the boxes the lines are broken around, where the
//! children go and which bytes they stand in (ADR-0452 §5).

use std::ops::Range;

use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::typography::{PlaceholderDimensions, PlaceholderSpan};
use flui_rendering::RenderResult;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::traits::TextBaseline;
use smallvec::SmallVec;

use crate::shown::InlineParts;

/// The boxes of a text's inline children, in the order of its measured placeholders.
pub(super) type InlineBoxes = SmallVec<[PlaceholderDimensions; 4]>;

/// What an inline child is measured under in a text whose lines break at `max_width`, or that may
/// be so wide where they do not break.
pub(super) fn child_constraints(max_width: f64) -> BoxConstraints {
    BoxConstraints::new(0.0, max_width, 0.0, f64::INFINITY)
}

/// The boxes a text's width is asked with: `width_of` each of its `count` inline children. A
/// height and a baseline do not enter a width.
pub(super) fn boxes_of_widths(
    count: usize,
    mut width_of: impl FnMut(usize) -> RenderResult<f64>,
) -> RenderResult<InlineBoxes> {
    (0..count)
        .map(|slot| {
            Ok(PlaceholderDimensions {
                width: width_of(slot)?,
                height: 0.0,
                baseline_offset: None,
            })
        })
        .collect()
}

/// The boxes of `count` inline children. `baselines` has the baseline each placeholder is
/// aligned by, `None` for one aligned otherwise, and `measure` answers the size of the child at a
/// slot with its distance to that baseline.
///
/// A child beyond the text's placeholders is measured too, so the painter refuses the
/// measurement with both numbers.
pub(super) fn boxes_of_children(
    count: usize,
    baselines: impl IntoIterator<Item = Option<TextBaseline>>,
    mut measure: impl FnMut(usize, Option<TextBaseline>) -> RenderResult<(Size, Option<f64>)>,
) -> RenderResult<InlineBoxes> {
    if count == 0 {
        return Ok(InlineBoxes::new());
    }
    let mut baselines = baselines.into_iter();
    (0..count)
        .map(|slot| {
            let (size, baseline_offset) = measure(slot, baselines.next().flatten())?;
            Ok(PlaceholderDimensions {
                width: size.width,
                height: size.height,
                baseline_offset,
            })
        })
        .collect()
}

/// Lays each inline child out once under `of_child` and answers its box, as
/// [`boxes_of_children`] does.
///
/// It is asked before the text context is lent: a child may be a text itself.
pub(super) fn lay_out_children(
    ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    of_child: BoxConstraints,
    baselines: impl IntoIterator<Item = Option<TextBaseline>>,
) -> RenderResult<InlineBoxes> {
    boxes_of_children(ctx.child_count(), baselines, |slot, baseline| {
        let size = ctx.layout_child(slot, of_child)?;
        let distance = match baseline {
            Some(baseline) => ctx.child_distance_to_actual_baseline(slot, baseline)?,
            None => None,
        };
        Ok((size, distance))
    })
}

/// The boxes of the inline children under `$of_child`, each measured without laying it out: the
/// three contexts that measure so share the names of their methods and no type.
macro_rules! dry_boxes {
    ($ctx:expr, $of_child:expr, $baselines:expr) => {{
        let of_child = $of_child;
        $crate::text::inline_children::boxes_of_children(
            $ctx.child_count(),
            $baselines,
            |slot, baseline| {
                let size = $ctx.child_dry_layout(slot, of_child)?;
                let distance = match baseline {
                    Some(baseline) => $ctx.child_dry_baseline(slot, of_child, baseline)?,
                    None => None,
                };
                Ok((size, distance))
            },
        )
    }};
}
pub(super) use dry_boxes;

/// Puts each inline child where the lines just laid out have its placeholder, `rects` in slot
/// order, and records in `parts` which have a place.
pub(super) fn place_children(
    ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    parts: &mut InlineParts,
    rects: &[Option<Rect>],
) {
    for (slot, rect) in rects.iter().enumerate() {
        if let Some(rect) = rect {
            ctx.position_child(slot, Offset::new(rect.left(), rect.top()));
        }
    }
    parts.commit(ctx, rects);
}

/// The bytes of the character of each inline child `parts` shows, in text order; `characters` has
/// where that of each child starts.
pub(super) fn shown_characters(
    parts: &InlineParts,
    characters: impl Iterator<Item = usize>,
) -> impl Iterator<Item = Range<usize>> {
    characters
        .enumerate()
        .filter(|&(slot, _)| parts.shows(slot))
        .map(|(_, byte)| byte..byte + PlaceholderSpan::TEXT.len())
}

/// The parts of `range` outside the characters `children`, in text order: what is highlighted
/// behind the glyphs. A child that paints a background would hide a highlight behind it, so its
/// own is painted over it.
pub(super) fn between_children(
    range: Range<usize>,
    children: impl Iterator<Item = Range<usize>>,
) -> SmallVec<[Range<usize>; 4]> {
    let mut parts = SmallVec::new();
    let mut from = range.start;
    for child in children {
        if range.contains(&child.start) {
            if from < child.start {
                parts.push(from..child.start);
            }
            from = child.end;
        }
    }
    if from < range.end {
        parts.push(from..range.end);
    }
    parts
}
