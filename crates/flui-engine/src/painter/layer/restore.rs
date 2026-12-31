//! Closing a compositing layer: its content goes into a target of its own, or
//! into its parent where the layer changes nothing of it.

use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;
use smallvec::SmallVec;

use super::super::{
    FramePainter,
    bounds::{OffscreenLayer, offscreen_layer},
    opacity_elision::{OpacityGroup, try_elide_opacity_segment, weigh_letters_by_tint},
};
use crate::record::{
    budget::RecordingBudget,
    command_ir::{DrawItem, DrawSegment, FilterOp, PendingOpacityLayer, RecordError},
    compositor::{ClosedLayer, LayerComposite, ParentRecording},
    image_source::MOST_QUAD_FILTERS,
};

/// What a layer recorded: its items, then the segment open when it closed.
pub(in crate::painter) struct LayerContent {
    items: Vec<DrawItem>,
    last: Box<DrawSegment>,
}

impl LayerContent {
    /// The one item of a layer that holds nothing else, a segment with no error.
    fn only_item(&self) -> Option<&DrawItem> {
        match self.items.as_slice() {
            [item] if self.last.is_empty() && self.last.recording_result().is_ok() => Some(item),
            _ => None,
        }
    }

    /// The one filter of a layer that holds nothing else, and the empty segment left open after it.
    pub(in crate::painter) fn into_only_filter(
        mut self,
    ) -> Result<(Box<FilterOp>, Box<DrawSegment>), Self> {
        if !matches!(self.only_item(), Some(DrawItem::Filter(_))) {
            return Err(self);
        }
        let Some(DrawItem::Filter(filter)) = self.items.pop() else {
            unreachable!("BUG: the only item is a filter");
        };
        Ok((filter, self.last))
    }

    /// What the layer spent, and what was refused in it.
    pub(in crate::painter) fn budget(&self) -> &RecordingBudget {
        &self.last.budget
    }

    /// Makes the one finished segment of a layer that holds nothing else its last one, and
    /// answers the empty one it replaces.
    ///
    /// A group in this one that took no target left its draws so: they are this group's own, and
    /// fades one in another take no target either.
    fn open_only_segment(&mut self) -> Option<Box<DrawSegment>> {
        let Some(DrawItem::Segment(_)) = self.only_item() else {
            return None;
        };
        let Some(DrawItem::Segment(only)) = self.items.pop() else {
            unreachable!("BUG: the only item is a segment");
        };
        Some(std::mem::replace(&mut self.last, only.into_boxed()))
    }

    /// Takes the one group of a layer that holds nothing else, where that group filters the same
    /// `bounds` and changes nothing else, and one quad has room for its filters and `more`: it applies
    /// those of both then.
    fn take_only_filtered_group(
        &mut self,
        bounds: Rect<f64>,
        more: usize,
    ) -> Option<PendingOpacityLayer> {
        let Some(DrawItem::OpacityLayer(group)) = self.only_item() else {
            return None;
        };
        let filters_alone = !group.filters.is_empty()
            && group.filters.len() + more <= MOST_QUAD_FILTERS
            && (1.0 - group.opacity).abs() <= f32::EPSILON
            && group.blend == BlendMode::SrcOver
            && group.composite_clip.is_none()
            && group.bounds == bounds;
        if !filters_alone {
            return None;
        }
        let Some(DrawItem::OpacityLayer(group)) = self.items.pop() else {
            unreachable!("BUG: the only item is a group");
        };
        Some(group)
    }
}

impl FramePainter {
    /// Close the current compositing layer and composite or splice its recorded
    /// content onto the parent.
    pub(crate) fn restore_layer(&mut self) {
        if !self.count_restore() {
            return;
        }
        // The region of the layer still open: what it may show is asked of the layers around it
        // and of itself.
        let region = self.closing_region();
        let has_content = !self.current_segment.is_empty() || !self.draw_order.is_empty();
        let (parent, closed) = self
            .compositor
            .pop_layer(has_content)
            .expect("BUG: a counted restore has a layer open");
        self.state.end_clip_group();
        let content = self.return_to(parent);
        let mut budget = content.last.budget.clone();
        // What the layer recorded stays charged where it is drawn: the segments of a frame share one bound.
        let around = self.current_segment.budget.charges();
        let recorded = budget.charges();
        self.current_segment.budget.set_charges(recorded);
        let region = region.unwrap_or_else(|error| {
            budget.record_error(error);
            Rect::ZERO
        });
        match closed {
            ClosedLayer::Composited(composite) => {
                if !self.composite_layer(content, composite, region) {
                    self.current_segment.budget.set_charges(around);
                }
            }
            ClosedLayer::Filtered { spec, clip } => {
                // The segment stays open until the filter is known to show: one taken from the pool here
                // would lose its charge with the filter's.
                if !self.queue_image_filter(spec, content.last, content.items, clip) {
                    self.current_segment.budget.set_charges(around);
                }
            }
            ClosedLayer::Spliced => {
                self.finish_current_segment();
                self.splice_layer_content(content);
            }
            ClosedLayer::Dropped => {
                self.discard(content);
                self.current_segment.budget.set_charges(around);
            }
        }
        self.current_segment.budget.adopt_error_from(&budget);
    }

    /// Counts a restore, and answers whether it closes a layer the painter opened: not one it
    /// suppressed, whose count it takes back, nor one that is open around what records now.
    pub(in crate::painter) fn count_restore(&mut self) -> bool {
        let floor = self.compositor.floor();
        if self.suppressed_layer_depth > floor.suppressed {
            self.suppressed_layer_depth -= 1;
            return false;
        }
        if self.suppressed_layer_depth != 0 || self.compositor.depth() <= floor.depth {
            // A list with more restores than saves: closing a layer the walk
            // opened around it would composite its siblings in the wrong
            // layer (ADR-0463 §1).
            tracing::warn!(
                depth = self.compositor.depth(),
                floor = floor.depth,
                "FramePainter::restore_layer: no layer open above the floor"
            );
            return false;
        }
        true
    }

    /// The device region of the innermost open layer: its own, or what can show in it.
    fn closing_region(&self) -> Result<Rect<f64>, RecordError> {
        self.compositor.peek_layer_bounds().map_or_else(
            || self.filter_desired_output(),
            |b| {
                Ok(Rect::from_ltrb(
                    f64::from(b[0]),
                    f64::from(b[1]),
                    f64::from(b[0] + b[2]),
                    f64::from(b[1] + b[3]),
                ))
            },
        )
    }

    /// Goes on with the recording a layer set aside, and answers what the layer recorded.
    pub(in crate::painter) fn return_to(&mut self, parent: ParentRecording) -> LayerContent {
        LayerContent {
            items: std::mem::replace(&mut self.draw_order, parent.draw_order),
            last: std::mem::replace(&mut self.current_segment, parent.segment),
        }
    }

    /// Gives back what a layer recorded without drawing it.
    pub(in crate::painter) fn discard(&mut self, content: LayerContent) {
        self.segment_pool.recycle_draw_items(content.items);
        self.segment_pool.park_segment(content.last);
    }

    /// Gives back a segment that draws nothing and what it was charged, which is the capacity it retains: whoever
    /// takes it from the pool next is charged for that again.
    pub(in crate::painter) fn park_unused(&mut self, segment: Box<DrawSegment>) {
        let (bytes, elements) = segment.charged_footprint();
        self.current_segment.budget.release(bytes, elements);
        self.segment_pool.park_segment(segment);
    }

    /// Draws `content` as one picture of `region`: spliced into the parent where each draw can
    /// carry what the composite does, in a target of its own where not. Answers whether it is drawn.
    fn composite_layer(
        &mut self,
        mut content: LayerContent,
        composite: LayerComposite,
        region: Rect<f64>,
    ) -> bool {
        if let Some(empty) = content.open_only_segment() {
            self.park_unused(empty);
        }
        weigh_letters_by_tint(&mut content.last, &mut content.items, &composite.filters);
        let clip_bounds = self.clip_bounds();
        if region.width() <= 0.0 || region.height() <= 0.0 {
            tracing::trace!(
                bounds = ?region,
                "FramePainter::restore_layer: empty region, layer dropped"
            );
            self.discard(content);
            return false;
        }
        let group = OpacityGroup {
            composite: composite.group,
            filters: &composite.filters,
            composite_clip: composite.clip.as_ref(),
            offscreen_items: &content.items,
            composite_bounds: region,
            clip_bounds,
            parent_scissor: self.state.current_scissor(),
            reads: self.compositor.reads(self.size),
        };
        if try_elide_opacity_segment(&mut content.last, group) {
            let is_drawn = composite.group.alpha() > 0.0 && !content.last.is_empty();
            if is_drawn {
                self.finish_current_segment();
                self.splice_layer_content(content);
            } else {
                self.discard(content);
            }
            tracing::trace!(
                opacity = composite.group.alpha(),
                "FramePainter::restore_layer: elided disjoint SrcOver OpacityLayer"
            );
            return is_drawn;
        }
        let boxes = offscreen_layer(
            region,
            composite.group,
            &composite.filters,
            &content.last,
            &content.items,
        );
        if boxes.bounds.width() <= 0.0 || boxes.bounds.height() <= 0.0 {
            tracing::trace!(
                bounds = ?boxes.bounds,
                "FramePainter::restore_layer: empty content bounds, layer dropped"
            );
            self.discard(content);
            return false;
        }
        let pending = self.pending_layer(content, composite, &boxes);
        tracing::trace!(
            "FramePainter::restore_layer: queued OpacityLayer \
             (opacity={:.3}, blend={:?}, filters={:?}, bounds={:?})",
            pending.opacity,
            pending.blend,
            pending.filters,
            pending.bounds
        );
        self.note_composited_layer_bounds(region);
        self.recording()
            .target
            .push_apart(DrawItem::OpacityLayer(pending));
        true
    }

    /// The layer to queue for a target of its own, in the boxes `boxes`.
    fn pending_layer(
        &mut self,
        mut content: LayerContent,
        composite: LayerComposite,
        boxes: &OffscreenLayer,
    ) -> PendingOpacityLayer {
        let joined = if composite.filters.is_empty() {
            None
        } else {
            content.take_only_filtered_group(boxes.bounds, composite.filters.len())
        };
        let (items, final_segment, filters) = if let Some(mut inner) = joined {
            self.park_unused(content.last);
            inner.filters.extend(composite.filters);
            (inner.items, inner.final_segment, inner.filters)
        } else {
            (content.items, content.last.seal_boxed(), composite.filters)
        };
        PendingOpacityLayer {
            items,
            final_segment,
            opacity: composite.group.alpha() as f32,
            bounds: boxes.bounds,
            content: boxes.content,
            blend: composite.group.blend(),
            filters,
            composite_clip: composite.clip,
            half: composite.half,
            shown_as: SmallVec::new(),
            shared: None,
            stage: None,
        }
    }

    /// Splice a layer's content into its parent's draw order, for a layer
    /// that composites nothing of its own: its items, then its last segment.
    fn splice_layer_content(&mut self, content: LayerContent) {
        self.recording().target.extend(content.items);
        if content.last.is_empty() {
            self.park_unused(content.last);
        } else {
            let sealed = content.last.seal_boxed();
            self.draw_order.push(DrawItem::Segment(sealed));
        }
    }
}
