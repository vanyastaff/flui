//! What a paragraph does with its inline children: the boxes its painter breaks the lines
//! around, their places, and what is painted for them (ADR-0452 §5).

use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::paint::Paint;
use flui_painting::typography::{
    InlineSpan, PlaceholderAlignment, PlaceholderDimensions, PlaceholderSize, PlaceholderSpan,
    TextBaseline as PainterBaseline,
};
use flui_rendering::RenderResult;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::traits::TextBaseline;
use smallvec::SmallVec;
use std::ops::Range;

use super::RenderParagraph;

/// The boxes of a text's inline children, in the order of its measured placeholders.
pub(super) type InlineBoxes = SmallVec<[PlaceholderDimensions; 4]>;

/// What an inline child is measured under in a paragraph whose lines break at `max_width`, or
/// that may be so wide where they do not break.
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

/// The measured placeholders of `text`, each with the byte of its character, in the order of the
/// children that fill them.
fn measured(text: &InlineSpan) -> impl Iterator<Item = (usize, &PlaceholderSpan)> {
    text.placeholders()
        .filter(|(_, placeholder)| placeholder.size == PlaceholderSize::Measured)
}

impl RenderParagraph {
    /// The boxes of `count` inline children. `measure` answers the size of the child at a slot,
    /// with its distance to the baseline it is asked for: only a placeholder aligned by its
    /// baseline asks.
    ///
    /// A child beyond the text's placeholders is measured too, so the painter refuses the
    /// measurement with both numbers.
    pub(super) fn inline_boxes(
        &self,
        count: usize,
        mut measure: impl FnMut(usize, Option<TextBaseline>) -> RenderResult<(Size, Option<f64>)>,
    ) -> RenderResult<InlineBoxes> {
        if count == 0 {
            return Ok(InlineBoxes::new());
        }
        let mut placeholders = self.painter.text().into_iter().flat_map(measured);
        (0..count)
            .map(|slot| {
                let baseline = placeholders
                    .next()
                    .filter(|(_, own)| own.alignment == PlaceholderAlignment::Baseline)
                    .map(|(_, own)| match own.baseline {
                        PainterBaseline::Alphabetic => TextBaseline::Alphabetic,
                        PainterBaseline::Ideographic => TextBaseline::Ideographic,
                    });
                let (size, baseline_offset) = measure(slot, baseline)?;
                Ok(PlaceholderDimensions {
                    width: size.width,
                    height: size.height,
                    baseline_offset,
                })
            })
            .collect()
    }

    /// Puts each inline child where the lines just laid out have its placeholder, and records
    /// which have a place.
    pub(super) fn place_inline_children(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) {
        if ctx.child_count() == 0 {
            return;
        }
        let rects = self.painter.placeholder_rects();
        for (slot, rect) in rects.iter().enumerate() {
            if let Some(rect) = rect {
                ctx.position_child(slot, Offset::new(rect.left(), rect.top()));
            }
        }
        self.inline_parts.commit(ctx, rects);
    }

    /// The bytes of the character of each inline child that is shown, in text order.
    fn shown_children(&self) -> impl Iterator<Item = Range<usize>> {
        self.painter
            .text()
            .into_iter()
            .flat_map(measured)
            .enumerate()
            .filter(|&(slot, _)| self.inline_parts.shows(slot))
            .map(|(_, (byte, _))| byte..byte + PlaceholderSpan::TEXT.len())
    }

    /// The parts of `range` that no shown inline child stands in, in text order: what is
    /// highlighted behind the glyphs.
    pub(super) fn between_children(&self, range: Range<usize>) -> SmallVec<[Range<usize>; 4]> {
        let mut parts = SmallVec::new();
        let mut from = range.start;
        // A paragraph with no children is not asked for its placeholders.
        if self.embeds_children() {
            for child in self.shown_children() {
                if range.contains(&child.start) {
                    if from < child.start {
                        parts.push(from..child.start);
                    }
                    from = child.end;
                }
            }
        }
        if from < range.end {
            parts.push(from..range.end);
        }
        parts
    }

    /// Paints the shown inline children in the order of the text, then the highlight over each
    /// that is selected: behind it, a child that paints a background would hide it.
    pub(super) fn paint_inline_children(&self, ctx: &mut PaintContext<'_, Variable>) {
        for slot in 0..ctx.child_count() {
            if self.inline_parts.shows(slot) {
                ctx.paint_child(slot);
            }
        }
        let Some(selected) = self.highlighted() else {
            return;
        };
        let paint = Paint::fill(self.interaction().selection_color);
        let within = self.keeps_within(ctx.size());
        for child in self.shown_children() {
            if !selected.contains(&child.start) {
                continue;
            }
            for rect in self.selection_rects(child, within) {
                ctx.canvas().draw_rect(rect, &paint);
            }
        }
    }

    /// The boxes of the text in `range` that are to be highlighted, cut to `within`. The blanks
    /// a line ends with stand past it.
    pub(super) fn selection_rects(
        &self,
        range: Range<usize>,
        within: Option<Rect>,
    ) -> impl Iterator<Item = Rect> {
        self.painter
            .boxes_for_selection(range.start, range.end)
            .into_iter()
            .filter_map(move |text_box| match within {
                Some(within) => text_box.rect.intersect(&within),
                None => Some(text_box.rect),
            })
            .filter(|rect| !rect.is_empty())
    }
}
