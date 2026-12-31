//! Opening a compositing layer (`save_layer`, `save_layer_clipped`, `save_layer_with_filter`,
//! `save_layer_with_image_filter`) for [`FramePainter`]; [`restore`] closes it.
//!
//! Bounds-growing image-filter demand propagation lives in
//! [`super::image_filter`], shader-mask recording in [`super::shader_mask`],
//! disjoint `SrcOver` opacity elision in [`super::opacity_elision`], and shared
//! primitive AABB geometry in [`super::bounds`].

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::GroupComposite;
use flui_painting::paint::{BlendMode, Paint};
use smallvec::smallvec;

use super::FramePainter;
use crate::{
    record::{
        clip_chain::{ClipChain, ClipOp},
        clip_geometry::{ValidatedAffine, ValidatedClip},
        command_ir::{
            GroupClip, ImageFilterSpec, LayerFilter, LayerFilterChain, RecordError, ScissorRect,
        },
        compositor::{GroupHalf, ParentRecording, SavedLayer},
    },
    shaders::keys::BlendSources,
};

mod restore;

/// What a saved layer runs over its children before it composites.
#[derive(Debug)]
pub(super) enum LayerFilters {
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
    pub(super) fn composite_region(&mut self, local_bounds: Option<Rect<f64>>) -> Rect<f64> {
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
    pub(super) fn composite_clip(&mut self, local_bounds: Option<Rect<f64>>) -> Option<GroupClip> {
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

    /// Draws what `draw` records as a layer of its own mixed by `mode`, where no blend state of the device draws in
    /// that mode, and answers whether it did. A fill `is_shaded` by an image, a program or a mesh gradient, or of
    /// vertices with a shader, has one source on every device, so it is such a layer under `Multiply` too. `draw`
    /// leaves the mode out and records as any draw under `SrcOver`, by the same instances, tiles and pipelines, and
    /// the layer shares its target, its pass and the copy of what is under it with others (ADR-0429 §4).
    ///
    /// A clip cuts the quad that shows the layer and not the draw.
    pub(super) fn mix_apart(
        &mut self,
        mode: BlendMode,
        is_shaded: bool,
        draw: impl FnOnce(&mut Self),
    ) -> bool {
        let sources = if is_shaded {
            BlendSources::One
        } else {
            self.blends
        };
        if sources.draws_in_place(mode) {
            return false;
        }
        if self.suppressed_layer_depth != 0 {
            // The frame has failed on a layer too deep, and nothing of it is shown.
            return true;
        }
        // It holds one draw and closes here, so it counts toward no limit of what a caller nests.
        let region = self.composite_region(None);
        let filters = LayerFilters::Color(LayerFilterChain::new());
        let clip = self.composite_clip(None);
        self.open_layer(
            Some(region),
            GroupComposite::new(1.0, mode),
            filters,
            clip,
            None,
        );
        draw(self);
        self.restore_layer();
        true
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
    /// in force and composites under that clip. One quad applies all of the
    /// chain: at most [`MOST_QUAD_FILTERS`](crate::record::image_source::MOST_QUAD_FILTERS) filters.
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

    pub(super) fn save_layer_impl(
        &mut self,
        bounds: Option<Rect<f64>>,
        composite: GroupComposite,
        filters: LayerFilters,
        composite_clip: Option<GroupClip>,
    ) {
        let half = self.native_views.take_half();
        let composite = half.map_or(composite, |half| {
            GroupComposite::new(composite.alpha(), half.blend())
        });
        if self.suppressed_layer_depth != 0 || self.compositor.nested() >= 64 {
            self.suppressed_layer_depth = self.suppressed_layer_depth.saturating_add(1);
            self.current_segment
                .budget
                .record_error(RecordError::Limit {
                    resource: "effect nesting",
                    requested: self
                        .compositor
                        .nested()
                        .saturating_add(self.suppressed_layer_depth),
                    limit: 64,
                });
            return;
        }
        self.open_layer(bounds, composite, filters, composite_clip, half);
    }

    /// Opens a layer whatever the depth it opens at.
    pub(super) fn open_layer(
        &mut self,
        bounds: Option<Rect<f64>>,
        composite: GroupComposite,
        filters: LayerFilters,
        composite_clip: Option<GroupClip>,
        half: Option<GroupHalf>,
    ) {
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
        let composite_clip = composite_clip
            .or_else(|| (!inherited.is_unclipped()).then_some(GroupClip { chain: inherited }));
        let scissor = inherited_scissor.filter(|_| !changes_nothing);
        let composite_clip = self.cut_by_the_scissor(composite_clip, scissor);

        let bounds_array = bounds.map(|r| [r.left(), r.top(), r.width(), r.height()]);
        let parent = ParentRecording {
            draw_order: std::mem::take(&mut self.draw_order),
            segment: self.take_current_segment(),
        };
        tracing::trace!(
            "FramePainter::save_layer: composite={:?}, \
             filters={:?}, image_filter={:?}, bounds={:?}",
            composite,
            chain,
            image_filter,
            bounds_array
        );
        let around = self.compositor.reads(self.size);
        let reads = (image_filter.as_ref()).map_or(around, |filter| filter.reads(around?));
        self.compositor.push_layer(SavedLayer {
            parent,
            composite,
            bounds: bounds_array.map(|a| a.map(|v| v as f32)),
            filters: chain,
            image_filter,
            composite_clip,
            half,
            gathers_a_picture: false,
            reads,
        });
    }

    /// `clip`, and `scissor` with it: the composite of a layer is cut by both.
    pub(super) fn cut_by_the_scissor(
        &mut self,
        clip: Option<GroupClip>,
        scissor: ScissorRect,
    ) -> Option<GroupClip> {
        let Some(scissor) = scissor else {
            return clip;
        };
        let mut clip = clip.unwrap_or_else(|| GroupClip {
            chain: ClipChain::default(),
        });
        let result = ValidatedClip::rect(scissor.bounds())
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
        Some(clip)
    }

    /// The regions of the groups queued in targets of their own, in draw order.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn queued_group_regions(&self) -> Vec<Rect<f64>> {
        let region = |item: &crate::record::command_ir::DrawItem| match item {
            crate::record::command_ir::DrawItem::OpacityLayer(group) => Some(group.bounds),
            _ => None,
        };
        self.draw_order.iter().filter_map(region).collect()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn queued_opacity_layer_count(&self) -> usize {
        self.draw_order
            .iter()
            .filter(|item| matches!(item, crate::record::command_ir::DrawItem::OpacityLayer(_)))
            .count()
    }
}
