//! The inline children of a paragraph: the placeholders of its spans they fill, and what is
//! painted for them (ADR-0452 §5).

use std::ops::Range;

use flui_foundation::Variable;
use flui_foundation::geometry::Rect;
use flui_painting::paint::Paint;
use flui_painting::typography::{
    InlineSpan, PlaceholderAlignment, PlaceholderSize, PlaceholderSpan,
    TextBaseline as PainterBaseline,
};
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::traits::TextBaseline;
use smallvec::SmallVec;

use super::RenderParagraph;
use crate::text::inline_children;

/// The measured placeholders of `text`, each with the byte of its character, in the order of the
/// children that fill them.
fn measured(text: &InlineSpan) -> impl Iterator<Item = (usize, &PlaceholderSpan)> {
    text.placeholders()
        .filter(|(_, placeholder)| placeholder.size == PlaceholderSize::Measured)
}

impl RenderParagraph {
    /// The baseline each inline child is asked for: none but one whose placeholder is aligned by
    /// its baseline.
    pub(super) fn child_baselines(&self) -> impl Iterator<Item = Option<TextBaseline>> {
        self.painter
            .text()
            .into_iter()
            .flat_map(measured)
            .map(|(_, placeholder)| {
                (placeholder.alignment == PlaceholderAlignment::Baseline).then_some(
                    match placeholder.baseline {
                        PainterBaseline::Alphabetic => TextBaseline::Alphabetic,
                        PainterBaseline::Ideographic => TextBaseline::Ideographic,
                    },
                )
            })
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
        inline_children::place_children(ctx, &mut self.inline_parts, rects);
    }

    /// The bytes of the character of each inline child that is shown, in text order.
    fn shown_children(&self) -> impl Iterator<Item = Range<usize>> {
        let characters = self.painter.text().into_iter().flat_map(measured);
        inline_children::shown_characters(&self.inline_parts, characters.map(|(byte, _)| byte))
    }

    /// The parts of `range` that no shown inline child stands in, in text order: what is
    /// highlighted behind the glyphs.
    pub(super) fn between_children(&self, range: Range<usize>) -> SmallVec<[Range<usize>; 4]> {
        // A paragraph with no children is not asked for its placeholders.
        let children = self.embeds_children().then(|| self.shown_children());
        inline_children::between_children(range, children.into_iter().flatten())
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
