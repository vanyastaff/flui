//! A display list recorded beneath the panes of glass before it, where it meets none of them (ADR-0230).
//!
//! A feed draws a picture, the glass on it, the next picture and the glass on that one. In the order they
//! are recorded each pane reads a page with one picture more, so each copies it anew, between two passes
//! of the whole window. A picture that shares no pixel with what the panes before it read, nor with what
//! was drawn on them, looks the same under them: recorded there, it leaves the panes one after another,
//! and they read one page.

use flui_painting::{DamageExtent, DisplayList};

use super::{FramePainter, backdrop::MOST_PANES, layer::is_projective};
use crate::record::{
    command_ir::{DrawItem, DrawSegment},
    ink::PixelBox,
};

/// The pixels a draw may reach past the extent of its list once that is mapped: a thin stroke is drawn a
/// pixel wide whatever the map leaves of it, an edge is fitted to the grid, and both have a fringe.
const FRINGE: f64 = 2.0;

/// What stands above the list being recorded: the panes it went beneath and the segment on them.
#[must_use = "`FramePainter::come_up` puts the panes and what is on them back"]
pub(crate) struct Above {
    panes: Vec<DrawItem>,
    segment: Box<DrawSegment>,
    /// Where in the order the segment stood that the list goes on in, if it was in it.
    reopened_at: Option<usize>,
}

impl FramePainter {
    /// Opens the segment beneath the panes the order ends in, for `list`, where no pixel `list` may
    /// change is one that they read or that was drawn since the first of them. `None` where the list is
    /// recorded in its place.
    ///
    /// Not beneath a pane of a group the application gave: a later pane of that group shows the page
    /// without what was drawn after the first.
    pub(crate) fn go_beneath(&mut self, list: &DisplayList) -> Option<Above> {
        if !matches!(self.draw_order.last(), Some(DrawItem::Backdrop(_))) {
            return None;
        }
        let drawn = self.reached_by(list)?;
        // Outside every layer and surface the order holds the rects of a partial frame before this one
        // too, which are drawn in passes of their own.
        let begins = match self.partial_rects.last() {
            Some(rect) if self.compositor.depth() == 0 && !self.mesh_surfaces.is_recording() => {
                rect.items.start
            }
            _ => 0,
        };
        let end = self.draw_order.len();
        let mut first = end;
        while first > begins
            && let DrawItem::Backdrop(pane) = &self.draw_order[first - 1]
        {
            if pane.is_group_given || end - first == MOST_PANES {
                return None;
            }
            let read = pane.read.or_else(|| self.read_by(pane))?;
            first -= 1;
            if let DrawItem::Backdrop(pane) = &mut self.draw_order[first] {
                pane.read = Some(read);
            }
            if read.meets(drawn) {
                return None;
            }
        }
        if first == end
            || (!self.current_segment.is_empty() && !self.current_segment.is_apart_from(drawn))
        {
            return None;
        }
        let panes = self.draw_order.split_off(first);
        let budget = self.current_segment.budget.clone();
        let last = (first > begins)
            .then(|| (self.draw_order).pop_if(|item| matches!(item, DrawItem::Segment(_))))
            .flatten();
        let reopened_at = last.is_some().then_some(self.draw_order.len());
        let beneath = if let Some(DrawItem::Segment(sealed)) = last {
            let mut open = sealed.into_boxed();
            open.budget = budget;
            open
        } else {
            self.segment_pool.successor(budget)
        };
        let segment = std::mem::replace(&mut self.current_segment, beneath);
        Some(Above {
            panes,
            segment,
            reopened_at,
        })
    }

    /// Puts back what [`Self::go_beneath`] took away, after the list recorded beneath it.
    pub(crate) fn come_up(&mut self, above: Above) {
        let Above {
            panes,
            segment,
            reopened_at,
        } = above;
        // No segment is taken from the pool here: the charge for what one retains would stay on the
        // frame's budget, once a list.
        let mut budget = self.current_segment.budget.clone();
        let beneath = std::mem::replace(&mut self.current_segment, segment);
        if reopened_at == Some(self.draw_order.len()) || !beneath.is_empty() {
            self.draw_order
                .push(DrawItem::Segment(beneath.seal_boxed()));
        } else {
            let (bytes, elements) = beneath.charged_footprint();
            budget.release(bytes, elements);
            self.segment_pool.park_segment(beneath);
        }
        self.current_segment.budget = budget;
        self.draw_order.extend(panes);
    }

    /// The pixels of the target `list` may change where it is drawn now, or more. `None` where they are
    /// not told: under a map that turns or shears, whose boxes hold less than the ink, and in a layer
    /// that is filtered, whose panes read what is drawn past the target too.
    fn reached_by(&self, list: &DisplayList) -> Option<PixelBox> {
        let map = self.state.current_transform_matrix();
        let is_upright = map.m[1] == 0.0 && map.m[4] == 0.0 && !is_projective(&map);
        if !is_upright
            || (self.compositor.layers().iter()).any(|layer| layer.image_filter.is_some())
            || !self.replay_resources.frame_graph().joins_composites()
        {
            return None;
        }
        let shown = self
            .shown_pixels()
            .map(|shown| PixelBox::of(shown.bounds()));
        let reached = match list.damage_extent()? {
            DamageExtent::Unbounded => shown?,
            DamageExtent::Bounded(extent) => {
                let fringe = FRINGE + list.physical_reach();
                let mapped = map.transform_rect(&extent).inflate(fringe, fringe);
                let mapped = PixelBox::of(mapped).rounded_out();
                shown.map_or(mapped, |shown| mapped.cut_to(shown))
            }
        };
        (!reached.is_empty()).then_some(reached)
    }
}
