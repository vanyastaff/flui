//! The boxes a paragraph's text holds, as its spec states them and as Parley sets them
//! (ADR-0452 §3).
//!
//! A box stands at a U+FFFC of the text, which is no glyph there but a cluster of a run of its
//! own, as wide as the box. Where the boxes stand is part of what a text is shaped from; how
//! large each is and how it is aligned only end and place the lines, so a layout whose boxes
//! stand where another's do takes their sizes without a shaping.

use parley::{
    InlineBox, Layout, LineBreakContext, LineBreakOverrideFn, RangedBuilder, VerticalAlign,
};

use smallvec::SmallVec;

use super::shape::Unpainted;
use crate::text_boundaries::{OBJECT_REPLACEMENT, line_break_between};
use crate::text_layout::TextLayoutError;
use crate::typography::{PlaceholderAlignment, PlaceholderDimensions, SharedText, TextStyle};

/// One box of a paragraph's text, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct InlineBoxSpec {
    /// The byte offset of its U+FFFC in the spans' joined text.
    pub offset: usize,
    /// Width of the box.
    pub width: f32,
    /// Height of the box.
    pub height: f32,
    /// From the box's top down to its baseline; `None` is the bottom edge.
    pub baseline_offset: Option<f32>,
    /// Where it stands against the span its character is in.
    pub alignment: PlaceholderAlignment,
}

impl InlineBoxSpec {
    /// A box of `width` by `height` for the U+FFFC at byte `offset`, its bottom edge on the baseline.
    #[must_use]
    pub const fn new(offset: usize, width: f32, height: f32) -> Self {
        Self {
            offset,
            width,
            height,
            baseline_offset: None,
            alignment: PlaceholderAlignment::Baseline,
        }
    }

    /// Sets [`Self::baseline_offset`].
    #[must_use]
    pub fn baseline_offset(mut self, baseline_offset: impl Into<Option<f32>>) -> Self {
        self.baseline_offset = baseline_offset.into();
        self
    }

    /// Sets [`Self::alignment`].
    #[must_use]
    pub const fn alignment(mut self, alignment: PlaceholderAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// The box of `dimensions` at byte `offset`; refused where a length of it is negative or
    /// no finite `f32`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a length past `f32` is infinite there, which is refused"
    )]
    pub(crate) fn try_new(
        offset: usize,
        dimensions: PlaceholderDimensions,
        alignment: PlaceholderAlignment,
    ) -> Result<Self, TextLayoutError> {
        validate_lengths(dimensions)?;
        Ok(Self {
            offset,
            width: dimensions.width as f32,
            height: dimensions.height as f32,
            baseline_offset: dimensions.baseline_offset.map(|offset| offset as f32),
            alignment,
        })
    }

    /// Refuses `boxes` of which one stands at no U+FFFC of the text `spans` make, or out of the
    /// order of that text.
    pub(crate) fn validate_places<'t>(
        boxes: &[Self],
        mut spans: impl Iterator<Item = &'t str>,
    ) -> Result<(), TextLayoutError> {
        // The span the last box stands in, and where the text goes on past that box.
        let (mut span, mut span_start) = (spans.next().unwrap_or_default(), 0);
        let mut free = 0;
        for &Self { offset, .. } in boxes {
            while offset >= span_start + span.len()
                && let Some(next) = spans.next()
            {
                span_start += span.len();
                span = next;
            }
            let stands = offset >= free
                && span
                    .get(offset - span_start..)
                    .is_some_and(|rest| rest.starts_with(OBJECT_REPLACEMENT));
            if !stands {
                return Err(TextLayoutError::InvalidPlaceholderOffset { offset });
            }
            free = offset + OBJECT_REPLACEMENT.len_utf8();
        }
        Ok(())
    }

    /// The baseline Parley has the box by and how it aligns that: a box above the baseline and
    /// one below it are aligned by an edge, whatever baseline the box has of its own.
    fn aligned(&self) -> (Option<f32>, VerticalAlign) {
        match self.alignment {
            PlaceholderAlignment::Baseline => (self.baseline_offset, VerticalAlign::BASELINE),
            PlaceholderAlignment::AboveBaseline => (None, VerticalAlign::BASELINE),
            PlaceholderAlignment::BelowBaseline => (Some(0.0), VerticalAlign::BASELINE),
            PlaceholderAlignment::Top => (None, VerticalAlign::TEXT_TOP),
            PlaceholderAlignment::Bottom => (None, VerticalAlign::TEXT_BOTTOM),
            PlaceholderAlignment::Middle => (None, VerticalAlign::MIDDLE),
        }
    }

    /// Whether `set`, the box at its place in a layout, is as large as this and aligned as it is.
    fn is_as(&self, set: &InlineBox) -> bool {
        (set.width, set.height) == (self.width, self.height)
            && (set.baseline, set.vertical_align) == self.aligned()
    }

    fn write_to(&self, set: &mut InlineBox) {
        (set.width, set.height) = (self.width, self.height);
        (set.baseline, set.vertical_align) = self.aligned();
    }
}

/// Refuses `boxes` that Parley would not take at their places in the text of `spans`: one with a
/// length no box has, one that stands at no U+FFFC and one out of the order of the text.
pub(super) fn validate(
    boxes: &[InlineBoxSpec],
    spans: &[(SharedText, Option<TextStyle>)],
) -> Result<(), TextLayoutError> {
    for placed in boxes {
        validate_lengths(PlaceholderDimensions {
            width: f64::from(placed.width),
            height: f64::from(placed.height),
            baseline_offset: placed.baseline_offset.map(f64::from),
        })?;
    }
    InlineBoxSpec::validate_places(boxes, spans.iter().map(|(text, _)| text.as_str()))
}

/// Refuses `dimensions` of which one is negative or no finite `f32`, by the one that is.
fn validate_lengths(dimensions: PlaceholderDimensions) -> Result<(), TextLayoutError> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a length past `f32` is infinite there, which is refused"
    )]
    let is_length = |length: f64| {
        let length = length as f32;
        length.is_finite() && length >= 0.0
    };
    let PlaceholderDimensions {
        width,
        height,
        baseline_offset,
    } = dimensions;
    if !is_length(width) || !is_length(height) {
        return Err(TextLayoutError::InvalidPlaceholderSize { width, height });
    }
    match baseline_offset {
        Some(offset) if !is_length(offset) => {
            Err(TextLayoutError::InvalidPlaceholderBaseline { offset })
        }
        _ => Ok(()),
    }
}

/// Has `builder`, which builds `text`, set `boxes` in it, each by its index in the list, and
/// break the lines beside them as UAX #14 breaks the lines beside a U+FFFC: Parley's own answer
/// for a box is a break on each side whatever stands there.
///
/// A U+FFFC with no box is made a cluster of its own too, as the boundaries carets snap to have
/// it: UAX #29 would join a mark beside it to it.
pub(super) fn push(
    builder: &mut RangedBuilder<'_, Unpainted>,
    boxes: &[InlineBoxSpec],
    text: &str,
) {
    const BREAKS: &LineBreakOverrideFn = &breaks_beside_an_object;
    if !boxes.is_empty() {
        builder.set_line_break_override(Some(BREAKS));
    }
    let mut boxes = (0..).zip(boxes).peekable();
    for (at, object) in text.match_indices(OBJECT_REPLACEMENT) {
        if let Some((id, placed)) = boxes.next_if(|(_, placed)| placed.offset == at) {
            let (baseline, vertical_align) = placed.aligned();
            builder.push_inline_box(InlineBox {
                id,
                index: at,
                width: placed.width,
                height: placed.height,
                baseline,
                vertical_align,
            });
        } else {
            builder.push_shaping_split(at);
            builder.push_shaping_split(at + object.len());
        }
    }
}

fn breaks_beside_an_object(pair: LineBreakContext) -> Option<bool> {
    let (before, after) = (pair.before, pair.after);
    [before, after]
        .contains(&OBJECT_REPLACEMENT)
        .then(|| line_break_between(pair.before_before, before, after))
}

/// Whether the boxes of `layout` stand where `boxes` do.
pub(super) fn stand_as(layout: &Layout<Unpainted>, boxes: &[InlineBoxSpec]) -> bool {
    let set = layout.inline_boxes();
    set.len() == boxes.len() && set.zip(boxes).all(|(set, spec)| set.index == spec.offset)
}

/// Whether the boxes of `layout`, which stand where `boxes` do, are as large and aligned as they
/// are.
pub(super) fn are_as(layout: &Layout<Unpainted>, boxes: &[InlineBoxSpec]) -> bool {
    layout
        .inline_boxes()
        .zip(boxes)
        .all(|(set, spec)| spec.is_as(set))
}

/// Gives the boxes of `layout`, which stand where `boxes` do, the sizes and alignments of those.
/// Whether any differed: its lines are then to be broken again.
pub(super) fn edit(layout: &mut Layout<Unpainted>, boxes: &[InlineBoxSpec]) -> bool {
    let differing: SmallVec<[usize; 8]> = layout
        .inline_boxes()
        .zip(boxes)
        .enumerate()
        .filter(|(_, (set, spec))| !spec.is_as(set))
        .map(|(index, _)| index)
        .collect();
    for &index in &differing {
        layout.edit_inline_box(index, |set| boxes[index].write_to(set));
    }
    !differing.is_empty()
}

/// Whether a box of `layout`, a layout of `text`, stands at byte `at`.
pub(super) fn is_at(layout: &Layout<Unpainted>, text: &str, at: usize) -> bool {
    layout.inline_boxes().len() > 0
        && text
            .get(at..)
            .is_some_and(|rest| rest.starts_with(OBJECT_REPLACEMENT))
        && layout.inline_boxes().any(|set| set.index == at)
}
