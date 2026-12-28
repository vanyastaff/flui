//! The inline children of a field: what each is measured under, where it stands less what the
//! text is scrolled by, and what is painted for them (ADR-0452 §5).
//!
//! A child's parent data has its place in the laid-out text, and what reads it takes the scroll
//! off: a field of many lines is scrolled between two layouts by whoever holds its position, and
//! a scroll paints the field again and lays nothing out.

use std::ops::Range;

use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_painting::paint::Paint;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxHitTestContext, BoxLayoutContext, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::traits::TextBaseline;
use smallvec::SmallVec;

use super::RenderEditable;
use crate::text::inline_children;

/// The offset of a box's corner.
fn origin(place: Rect) -> Offset {
    Offset::new(place.left(), place.top())
}

impl RenderEditable {
    /// What an inline child is measured under in a field that may be `max_width` wide: no wider
    /// than its lines, or, on a line that does not break, than the field.
    pub(super) fn child_constraints(&self, max_width: f64) -> BoxConstraints {
        inline_children::child_constraints(if self.many.is_some() {
            self.text_width(max_width)
        } else {
            max_width
        })
    }

    /// The baseline each inline child is asked for: a chip stands on that of the words beside it.
    pub(super) fn child_baselines() -> impl Iterator<Item = Option<TextBaseline>> + use<> {
        std::iter::repeat(Some(TextBaseline::Alphabetic))
    }

    /// Puts each inline child where the lines just laid out have its placeholder, and records
    /// which have a place.
    pub(super) fn place_inline_children(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) {
        if ctx.child_count() > 0 {
            let rects = self.text.placeholder_rects();
            inline_children::place_children(ctx, &mut self.inline_parts, &rects);
        }
    }

    /// The slot of each inline child the field shows, with its box in the field, in text order.
    fn shown_places(&self) -> impl DoubleEndedIterator<Item = (usize, Rect)> {
        let scroll = self.scroll();
        self.text
            .placeholder_rects()
            .into_iter()
            .enumerate()
            .filter(|&(slot, _)| self.inline_parts.shows(slot))
            .filter_map(move |(slot, rect)| {
                let rect = rect?;
                Some((slot, rect.translate_offset(-scroll)))
            })
    }

    /// The slot and box of each inline child of which a field of `size` shows a part, in text
    /// order. The others are neither painted nor hit, whatever of them reaches outside their boxes.
    fn places_in_view(&self, size: Size) -> impl DoubleEndedIterator<Item = (usize, Rect)> {
        let field = Rect::from_origin_size(Point::ZERO, size);
        self.shown_places()
            .filter(move |(_, place)| place.overlaps(&field))
    }

    /// Whether an inline child in view takes the hit, the topmost first.
    pub(super) fn hit_test_inline_children(
        &self,
        ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>,
    ) -> bool {
        self.text.has_layout()
            && self
                .places_in_view(ctx.own_size())
                .rev()
                .any(|(slot, place)| ctx.hit_test_child_at_offset(slot, origin(place)))
    }

    /// The bytes of the character of each inline child that is shown, in text order.
    fn shown_children(&self) -> impl Iterator<Item = Range<usize>> {
        let characters = self.text.placeholders().iter().copied();
        inline_children::shown_characters(&self.inline_parts, characters)
    }

    /// The parts of `range` that no shown inline child stands in, in text order: what is
    /// highlighted behind the glyphs.
    pub(super) fn between_children(&self, range: Range<usize>) -> SmallVec<[Range<usize>; 4]> {
        inline_children::between_children(range, self.shown_children())
    }

    /// Paints the inline children in view, in the order of the text, then the highlight over each
    /// that is selected: behind it, a child that paints a background would hide it.
    pub(super) fn paint_inline_children(&self, ctx: &mut PaintContext<'_, Variable>) {
        if ctx.child_count() == 0 {
            return;
        }
        for (slot, place) in self.places_in_view(ctx.size()) {
            ctx.paint_child_at(slot, origin(place));
        }
        let Some(selected) = self.highlighted() else {
            return;
        };
        let paint = Paint::fill(self.selection_color);
        for child in self.shown_children() {
            if !selected.contains(&child.start) {
                continue;
            }
            for text_box in self.boxes_for_range(child) {
                ctx.canvas().draw_rect(text_box.rect, &paint);
            }
        }
    }
}
