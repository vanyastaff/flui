//! Compositing-layer lifecycle (`save_layer`, `save_layer_clipped`,
//! `save_layer_with_filter`, `save_layer_with_image_filter`, `restore_layer`)
//! for [`FramePainter`].
//!
//! Bounds-growing image-filter demand propagation lives in
//! [`super::image_filter`], shader-mask recording in [`super::shader_mask`],
//! disjoint `SrcOver` opacity elision in [`super::opacity_elision`], and shared
//! primitive AABB geometry in [`super::bounds`].

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::GroupComposite;
use flui_painting::paint::{BlendMode, Paint};
use smallvec::smallvec;

use super::{
    FramePainter,
    bounds::{OffscreenLayer, offscreen_layer},
    opacity_elision::{OpacityGroup, try_elide_opacity_segment, weigh_letters_by_tint},
};
use crate::{
    record::compositor::RestoreOutcome,
    record::{
        clip_chain::{ClipChain, ClipOp},
        clip_geometry::{ValidatedAffine, ValidatedClip},
        command_ir::{
            DrawItem, DrawSegment, GroupClip, ImageFilterSpec, LayerFilter, LayerFilterChain,
            PendingOpacityLayer, RecordError,
        },
    },
};

/// What a saved layer runs over its children before it composites.
#[derive(Debug)]
enum LayerFilters {
    /// A per-pixel color-filter chain; empty for a layer that filters nothing.
    Color(LayerFilterChain),
    /// A bounds-growing image filter, which reads its children past any scissor.
    Image(ImageFilterSpec),
}

/// Whether `matrix` maps the plane projectively rather than affinely, so
/// `Matrix4::transform_rect` does not bound the image of a rect.
pub(super) fn is_projective(matrix: &Matrix4) -> bool {
    let m = &matrix.m;
    m[3].abs() > f64::EPSILON || m[7].abs() > f64::EPSILON || (m[15] - 1.0).abs() > f64::EPSILON
}

impl FramePainter {
    /// Return the full viewport bounds as a device-pixel rect.
    #[must_use]
    pub(crate) fn viewport_bounds(&self) -> Rect<f64> {
        Rect::from_ltrb(
            0.0,
            0.0,
            f64::from(self.size.0 as f32),
            f64::from(self.size.1 as f32),
        )
    }

    /// `bounds` on the device grid where the matrix allows it, as the clip of
    /// [`Self::composite_clip`] is (ADR-0425 §4).
    fn fitted(&self, bounds: Option<Rect<f64>>) -> Option<Rect<f64>> {
        bounds.map(|bounds| self.state.fit_rect_bounds(bounds))
    }

    /// The device region a layer or an offscreen result composites over:
    /// `local_bounds` mapped through the current transform, cut by the clip
    /// bounds (the viewport, every ancestor scissor and a partial frame's
    /// damage scissor).
    fn composite_region(&mut self, local_bounds: Option<Rect<f64>>) -> Rect<f64> {
        let clip = self.clip_bounds();
        let ctm = self.state.current_transform_matrix();
        match local_bounds {
            Some(bounds) if !is_projective(&ctm) => ctm
                .transform_rect(&bounds)
                .intersect(&clip)
                .unwrap_or_else(|| Rect::from_xywh(clip.left(), clip.top(), 0.0, 0.0)),
            _ => clip,
        }
    }

    /// Capture inherited clip coverage, optionally intersecting local group bounds.
    /// Children record only their local suffix; inherited coverage is applied
    /// once to the finished group, after its effects.
    fn composite_clip(&mut self, local_bounds: Option<Rect<f64>>) -> Option<GroupClip> {
        let mut chain = self.state.clip_chain();
        if let Some(bounds) = local_bounds {
            let result = ValidatedClip::rect(self.state.fit_rect_bounds(bounds))
                .map_err(RecordError::Geometry)
                .and_then(|shape| {
                    ValidatedAffine::try_new(glam::DMat4::from_cols_array(
                        &self.state.current_transform_matrix().m,
                    ))
                    .map_err(RecordError::Geometry)
                    .and_then(|affine| {
                        chain.append(
                            shape,
                            affine,
                            ClipOp::Intersect,
                            true,
                            &mut self.current_segment.budget,
                        )
                    })
                });
            match result {
                Ok(updated) => chain = updated,
                Err(error) => self.current_segment.budget.record_error(error),
            }
        }
        (!chain.is_unclipped()).then_some(GroupClip { chain })
    }

    /// Open a compositing layer for group opacity or blend mode.
    ///
    /// `paint.color` RGB is intentionally ignored (group opacity comes from
    /// `paint.color.opacity()`; chroma comes only from an explicit
    /// `ColorFilter`), while `paint.blend_mode` composites over the layer's
    /// whole region (ADR-0099).
    pub(crate) fn save_layer(&mut self, bounds: Option<Rect<f64>>, paint: &Paint) {
        self.save_group(
            bounds,
            GroupComposite::new(f64::from(paint.color.opacity()), paint.blend_mode),
        );
    }

    /// Open a compositing layer for `composite`, over its whole region (ADR-0099).
    pub(crate) fn save_group(&mut self, bounds: Option<Rect<f64>>, composite: GroupComposite) {
        let region = self.composite_region(self.fitted(bounds));
        let composite_clip = self.composite_clip(bounds);

        self.save_layer_impl(
            Some(region),
            composite,
            LayerFilters::Color(LayerFilterChain::new()),
            composite_clip,
        );
    }

    /// Opens an isolated layer that composites with `blend` over the device
    /// image of `local_bounds`, cut by the clip bounds, and returns whether it
    /// opened.
    ///
    /// The bounds size the offscreen only and add no clip, so a caller that
    /// draws nothing past them composites no more than they cover, and bounds
    /// past the clip's packed range ([`ValidatedClip`]) cannot refuse the draw.
    /// At the nesting limit nothing opens: the limit is recorded as
    /// [`Self::save_layer`] records it, and the caller draws without the layer.
    pub(super) fn save_isolated_layer(
        &mut self,
        local_bounds: Rect<f64>,
        blend: BlendMode,
    ) -> bool {
        let region = self.composite_region(Some(local_bounds));
        let depth = self.compositor.depth();
        self.save_layer_impl(
            Some(region),
            GroupComposite::new(1.0, blend).isolated(),
            LayerFilters::Color(LayerFilterChain::new()),
            None,
        );
        if self.compositor.depth() > depth {
            true
        } else {
            self.restore_layer();
            false
        }
    }

    /// Open an isolated group whose inherited coverage is applied at composite.
    pub(crate) fn save_layer_clipped(&mut self, clip: GroupClip, bounds: Rect<f64>) {
        let clip_bounds = self.clip_bounds();
        let region = bounds
            .intersect(&clip_bounds)
            .unwrap_or_else(|| Rect::from_xywh(clip_bounds.left(), clip_bounds.top(), 0.0, 0.0));
        self.save_layer_impl(
            Some(region),
            GroupComposite::IDENTITY.isolated(),
            LayerFilters::Color(LayerFilterChain::new()),
            Some(clip),
        );
    }

    /// Open a compositing layer routed through a per-pixel [`LayerFilter`]
    /// before compositing.
    pub(crate) fn save_layer_with_filter(
        &mut self,
        bounds: Option<Rect<f64>>,
        filter: LayerFilter,
    ) {
        self.save_layer_with_filter_stages(bounds, smallvec![filter]);
    }

    /// Open a compositing layer routed through `stages` in order, over the
    /// region and under the clip [`Self::save_layer_with_filter`] takes: the
    /// lowering of one colour filter that is several stages.
    pub(crate) fn save_layer_with_filter_stages(
        &mut self,
        bounds: Option<Rect<f64>>,
        stages: LayerFilterChain,
    ) {
        let region = self.composite_region(self.fitted(bounds));
        let composite_clip = self.composite_clip(bounds);
        self.save_layer_impl(
            Some(region),
            GroupComposite::IDENTITY,
            LayerFilters::Color(stages),
            composite_clip,
        );
    }

    /// Open a compositing layer routed through a multi-stage
    /// [`LayerFilterChain`] before compositing. The layer's region is `bounds`
    /// as given; [`Self::save_layer_with_filter_stages`] cuts it to the clip
    /// in force and composites under that clip.
    pub(crate) fn save_layer_with_filter_chain(
        &mut self,
        bounds: Option<Rect<f64>>,
        filters: LayerFilterChain,
    ) {
        self.save_layer_impl(
            bounds,
            GroupComposite::IDENTITY,
            LayerFilters::Color(filters),
            None,
        );
    }

    /// Open a bounds-growing image filter layer routed through `DrawItem::Filter`
    /// on [`Self::restore_layer`].
    pub(crate) fn save_layer_with_image_filter(&mut self, spec: ImageFilterSpec) {
        if let Err(error) = spec.validate() {
            self.current_segment
                .budget
                .record_error(RecordError::Geometry(error));
        }
        self.save_layer_impl(
            None,
            GroupComposite::IDENTITY,
            LayerFilters::Image(spec),
            None,
        );
    }

    fn save_layer_impl(
        &mut self,
        bounds: Option<Rect<f64>>,
        composite: GroupComposite,
        filters: LayerFilters,
        composite_clip: Option<GroupClip>,
    ) {
        if self.suppressed_layer_depth != 0 || self.compositor.depth() >= 64 {
            self.suppressed_layer_depth = self.suppressed_layer_depth.saturating_add(1);
            self.current_segment
                .budget
                .record_error(RecordError::Limit {
                    resource: "effect nesting",
                    requested: self
                        .compositor
                        .depth()
                        .saturating_add(self.suppressed_layer_depth),
                    limit: 64,
                });
            return;
        }
        let inherited_scissor = self.state.current_scissor();
        let inherited = self.state.begin_clip_group();
        let (chain, image_filter) = match filters {
            LayerFilters::Color(chain) => (chain, None),
            LayerFilters::Image(spec) => (LayerFilterChain::new(), Some(spec)),
        };
        let changes_nothing = inherited.is_unclipped()
            && !crate::record::compositor::composites(
                composite,
                &chain,
                image_filter.is_some(),
                composite_clip.is_some(),
            );
        if changes_nothing {
            self.state.keep_group_scissor();
        }
        let mut composite_clip = composite_clip
            .or_else(|| (!inherited.is_unclipped()).then_some(GroupClip { chain: inherited }));

        if let Some(scissor) = inherited_scissor.filter(|_| !changes_nothing) {
            let clip = composite_clip.get_or_insert_with(|| GroupClip {
                chain: ClipChain::default(),
            });
            let rect = scissor.bounds();
            let result = ValidatedClip::rect(rect)
                .map_err(RecordError::Geometry)
                .and_then(|shape| {
                    clip.chain.append(
                        shape,
                        ValidatedAffine::try_new(glam::DMat4::IDENTITY)
                            .expect("BUG: identity is an admitted clip transform"),
                        ClipOp::Intersect,
                        true,
                        &mut self.current_segment.budget,
                    )
                });
            match result {
                Ok(chain) => clip.chain = chain,
                Err(error) => self.current_segment.budget.record_error(error),
            }
        }

        let bounds_array = bounds.map(|r| [r.left(), r.top(), r.width(), r.height()]);
        let saved_draw_order = std::mem::take(&mut self.draw_order);
        let saved_segment = self.take_current_segment();
        tracing::trace!(
            "FramePainter::save_layer: composite={:?}, \
             filters={:?}, image_filter={:?}, bounds={:?}",
            composite,
            chain,
            image_filter,
            bounds_array
        );
        self.compositor.push_layer(
            saved_draw_order,
            saved_segment,
            composite,
            bounds_array.map(|a| a.map(|v| v as f32)),
            chain,
            composite_clip,
        );
        if let Some(spec) = image_filter {
            self.compositor.set_top_image_filter(spec);
        }
    }

    /// Close the current compositing layer and composite or splice its recorded
    /// content onto the parent.
    pub(crate) fn restore_layer(&mut self) {
        let floor = self.compositor.floor();
        if self.suppressed_layer_depth > floor.suppressed {
            self.suppressed_layer_depth -= 1;
            return;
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
            return;
        }
        let offscreen_final_segment = self.take_current_segment();
        let mut child_budget = offscreen_final_segment.budget.clone();
        let offscreen_items = std::mem::take(&mut self.draw_order);

        let composite_bounds = self.compositor.peek_layer_bounds().map_or_else(
            || match self.filter_desired_output() {
                Ok(bounds) => bounds,
                Err(error) => {
                    child_budget.record_error(error);
                    Rect::ZERO
                }
            },
            |b| {
                Rect::from_ltrb(
                    f64::from(b[0]),
                    f64::from(b[1]),
                    f64::from(b[0] + b[2]),
                    f64::from(b[1] + b[3]),
                )
            },
        );

        let outcome =
            self.compositor
                .pop_layer(offscreen_final_segment, offscreen_items, composite_bounds);

        if !matches!(&outcome, RestoreOutcome::Underflow { .. }) {
            self.state.end_clip_group();
        }
        match outcome {
            RestoreOutcome::ImageFiltered {
                spec,
                offscreen_items,
                offscreen_final_segment,
                composite_clip,
                saved_segment,
                saved_draw_order,
            } => {
                let replaced = std::mem::replace(&mut self.current_segment, saved_segment);
                self.segment_pool.park_segment(replaced);
                self.draw_order = saved_draw_order;
                self.finish_current_segment();
                self.queue_image_filter(
                    spec,
                    offscreen_final_segment,
                    offscreen_items,
                    composite_clip,
                );
            }
            RestoreOutcome::Composite {
                mut offscreen_items,
                mut offscreen_final_segment,
                composite,
                composite_bounds,
                layer_filter,
                composite_clip,
                saved_segment,
                saved_draw_order,
            } => {
                let replaced = std::mem::replace(&mut self.current_segment, saved_segment);
                self.segment_pool.park_segment(replaced);
                self.draw_order = saved_draw_order;

                // A group in this one that took no target left its draws as one finished segment:
                // they are this group's own, so fades one in another take no target either.
                if offscreen_final_segment.is_empty()
                    && offscreen_final_segment.recording_result().is_ok()
                    && let Some(DrawItem::Segment(_)) = offscreen_items.first()
                    && offscreen_items.len() == 1
                    && let Some(DrawItem::Segment(only)) = offscreen_items.pop()
                {
                    let empty = std::mem::replace(&mut offscreen_final_segment, only.into_boxed());
                    self.segment_pool.park_segment(empty);
                }

                weigh_letters_by_tint(
                    &mut offscreen_final_segment,
                    &mut offscreen_items,
                    &layer_filter,
                );
                let clip_bounds = self.clip_bounds();
                if composite_bounds.width() <= 0.0 || composite_bounds.height() <= 0.0 {
                    self.segment_pool.recycle_draw_items(offscreen_items);
                    self.segment_pool.park_segment(offscreen_final_segment);
                    tracing::trace!(
                        bounds = ?composite_bounds,
                        "FramePainter::restore_layer: empty region, layer dropped"
                    );
                } else if try_elide_opacity_segment(
                    &mut offscreen_final_segment,
                    OpacityGroup {
                        composite,
                        filters: &layer_filter,
                        composite_clip: composite_clip.as_ref(),
                        offscreen_items: &offscreen_items,
                        composite_bounds,
                        clip_bounds,
                        parent_scissor: self.state.current_scissor(),
                    },
                ) {
                    if composite.alpha() > 0.0 && !offscreen_final_segment.is_empty() {
                        self.finish_current_segment();
                        self.splice_layer_content(offscreen_final_segment, offscreen_items);
                    } else {
                        self.segment_pool.recycle_draw_items(offscreen_items);
                        self.segment_pool.park_segment(offscreen_final_segment);
                    }
                    tracing::trace!(
                        opacity = composite.alpha(),
                        "FramePainter::restore_layer: elided disjoint SrcOver OpacityLayer"
                    );
                } else {
                    let OffscreenLayer { bounds, content } = offscreen_layer(
                        composite_bounds,
                        composite,
                        &layer_filter,
                        &offscreen_final_segment,
                        &offscreen_items,
                    );
                    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
                        self.segment_pool.recycle_draw_items(offscreen_items);
                        self.segment_pool.park_segment(offscreen_final_segment);
                        tracing::trace!(
                            bounds = ?bounds,
                            "FramePainter::restore_layer: empty content bounds, layer dropped"
                        );
                    } else {
                        self.finish_current_segment();
                        // Collapse consecutive nested color-filter layers with identical
                        // bounds and identity SrcOver compositing into one LayerFilterChain
                        // so `fold_layer_filter_chain` fuses them into a single GPU pass.
                        let can_collapse = !layer_filter.is_empty()
                            && offscreen_final_segment.is_empty()
                            && offscreen_final_segment.recording_result().is_ok()
                            && offscreen_items.len() == 1
                            && matches!(
                                &offscreen_items[0],
                                DrawItem::OpacityLayer(inner)
                                    if !inner.filters.is_empty()
                                        && (1.0 - inner.opacity).abs() <= f32::EPSILON
                                        && inner.blend == BlendMode::SrcOver
                                        && inner.composite_clip.is_none()
                                        && inner.bounds == bounds
                            );
                        let pending = if can_collapse {
                            self.segment_pool.park_segment(offscreen_final_segment);
                            let mut items = offscreen_items;
                            let Some(DrawItem::OpacityLayer(mut inner)) = items.pop() else {
                                unreachable!("matched single DrawItem::OpacityLayer above");
                            };
                            inner.filters.extend(layer_filter.iter().copied());
                            PendingOpacityLayer {
                                items: inner.items,
                                final_segment: inner.final_segment,
                                opacity: composite.alpha() as f32,
                                bounds,
                                content,
                                blend: composite.blend(),
                                filters: inner.filters,
                                composite_clip,
                                stage: None,
                            }
                        } else {
                            PendingOpacityLayer {
                                items: offscreen_items,
                                final_segment: offscreen_final_segment.seal_boxed(),
                                opacity: composite.alpha() as f32,
                                bounds,
                                content,
                                blend: composite.blend(),
                                filters: layer_filter,
                                composite_clip,
                                stage: None,
                            }
                        };
                        tracing::trace!(
                            "FramePainter::restore_layer: queued OpacityLayer \
                             (opacity={:.3}, blend={:?}, filters={:?}, bounds={:?})",
                            pending.opacity,
                            pending.blend,
                            pending.filters,
                            pending.bounds
                        );
                        self.note_composited_layer_bounds(composite_bounds);
                        self.recording()
                            .target
                            .push_apart(DrawItem::OpacityLayer(pending));
                    }
                }
            }
            RestoreOutcome::Reintegrate {
                offscreen_items,
                offscreen_final_segment,
                saved_segment,
                saved_draw_order,
            } => {
                let replaced = std::mem::replace(&mut self.current_segment, saved_segment);
                self.segment_pool.park_segment(replaced);
                self.draw_order = saved_draw_order;
                self.finish_current_segment();
                self.splice_layer_content(offscreen_final_segment, offscreen_items);
            }
            RestoreOutcome::Empty {
                offscreen_final_segment,
                saved_segment,
                saved_draw_order,
            } => {
                let replaced = std::mem::replace(&mut self.current_segment, saved_segment);
                self.segment_pool.park_segment(replaced);
                self.draw_order = saved_draw_order;
                self.segment_pool.park_segment(offscreen_final_segment);
            }
            RestoreOutcome::Underflow {
                current_segment,
                draw_order,
            } => {
                let replaced = std::mem::replace(&mut self.current_segment, current_segment);
                self.segment_pool.park_segment(replaced);
                self.draw_order = draw_order;
            }
        }
        self.current_segment.budget.adopt_error_from(&child_budget);
    }

    /// Splice a layer's content into its parent's draw order, for a layer
    /// that composites nothing of its own: its items, then its last segment.
    fn splice_layer_content(&mut self, final_segment: Box<DrawSegment>, items: Vec<DrawItem>) {
        let goes_on = match (self.draw_order.last(), items.first()) {
            (_, None | Some(DrawItem::Segment(_))) => true,
            (Some(DrawItem::Backdrop(last)), Some(DrawItem::Backdrop(first))) => {
                first.group.is_some() && first.is_in_the_group_of(last)
            }
            _ => false,
        };
        if !goes_on {
            self.recording().target.close();
        }
        self.draw_order.extend(items);
        if final_segment.is_empty() {
            self.segment_pool.park_segment(final_segment);
        } else {
            let sealed = final_segment.seal_boxed();
            self.draw_order.push(DrawItem::Segment(sealed));
        }
    }

    /// The regions of the groups queued in targets of their own, in draw order.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn queued_group_regions(&self) -> Vec<Rect<f64>> {
        let region = |item: &DrawItem| match item {
            DrawItem::OpacityLayer(group) => Some(group.bounds),
            _ => None,
        };
        self.draw_order.iter().filter_map(region).collect()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn queued_opacity_layer_count(&self) -> usize {
        self.draw_order
            .iter()
            .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
            .count()
    }
}
