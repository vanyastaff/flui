//! Offscreen layers: an opacity or compositing layer drawn into an
//! attachment of its own and composited onto its parent.
//!
//! - `GpuReplay::render_segment_to_offscreen` replays one `DrawSegment` into
//!   the destination its caller bound, cleared to transparent: an image
//!   filter's input and an advanced shape's foreground.
//! - `GpuReplay::render_layer_to_offscreen` replays a `PendingOpacityLayer`'s
//!   items and final segment into the attachment its caller bound, through
//!   the same item loop as the frame (`replay/items.rs`), with a transparent
//!   clear as the run's first load.
//! - `GpuReplay::flush_opacity_layer` composites a rendered layer onto its
//!   parent, through the advanced-blend path or the premultiplied `SrcOver`
//!   path.
//!
//! `&mut self` serializes the recursion through nested layers, and every
//! `flush_texture_batch*` drains `self.texture_batch` before it returns, so a
//! nested layer's instances never reach its parent's composite.

use crate::pixel_space::AttachmentOrigin;
use std::sync::Arc;

use crate::error::Result;

use crate::{
    filters::advanced_blend::{AdvancedBlendOp, flush_advanced_layer},
    filters::color_matrix::apply_color_matrix,
    filters::gamma::apply_gamma,
    filters::mode::apply_mode,
    frame::RenderTarget,
    graph::PassTarget,
    pipelines::set::PipelineSet,
    record::command_ir::{DrawSegment, LayerFilter, LayerFilterChain, PendingOpacityLayer},
    replay::GpuReplay,
    resources::GpuResources,
};

#[expect(
    clippy::too_many_arguments,
    reason = "the replay methods take device, queue, pipelines, resources and encoder as independent borrows of the frame's GPU state that the caller holds as separate locals"
)]
impl GpuReplay {
    /// Computes the integer-aligned intersection of `bounds` with the current
    /// attachment `[origin .. origin + viewport_size]`. Returns `None` when
    /// the intersection is empty.
    pub(crate) fn tight_attachment_bounds(
        bounds: flui_foundation::geometry::Rect<f64>,
        attachment_origin: AttachmentOrigin,
        viewport_size: (u32, u32),
    ) -> Option<(AttachmentOrigin, (u32, u32))> {
        let (vp_w, vp_h) = viewport_size;
        if vp_w == 0 || vp_h == 0 {
            return None;
        }
        if bounds.left().is_finite()
            && bounds.top().is_finite()
            && bounds.right().is_finite()
            && bounds.bottom().is_finite()
        {
            if bounds.is_empty() {
                return None;
            }
            let att_left = attachment_origin.x;
            let att_top = attachment_origin.y;
            let att_right = att_left + i64::from(vp_w);
            let att_bottom = att_top + i64::from(vp_h);

            let left = (bounds.left().floor() as i64).clamp(att_left, att_right);
            let top = (bounds.top().floor() as i64).clamp(att_top, att_bottom);
            let right = (bounds.right().ceil() as i64).clamp(att_left, att_right);
            let bottom = (bounds.bottom().ceil() as i64).clamp(att_top, att_bottom);
            let w = (right - left).max(0) as u32;
            let h = (bottom - top).max(0) as u32;
            if w == 0 || h == 0 {
                return None;
            }
            Some((AttachmentOrigin::new(left, top), (w, h)))
        } else {
            Some((attachment_origin, viewport_size))
        }
    }

    /// Renders an `AdvancedShapeOp` into the foreground transient the frame
    /// graph bound to its stage, sized to `op.device_bounds ∩ attachment`,
    /// and composites it via `flush_advanced_layer`.
    pub(crate) fn flush_advanced_shape(
        &mut self,
        op: &crate::record::command_ir::AdvancedShapeOp,
        backdrop_texture: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<()> {
        let Some((tight_origin, tight_dim)) =
            Self::tight_attachment_bounds(op.device_bounds, self.attachment_origin, viewport_size)
        else {
            return Ok(());
        };
        let previous_origin = std::mem::replace(&mut self.attachment_origin, tight_origin);
        let previous_size = std::mem::replace(&mut self.uniform_size, tight_dim);
        let previous_binding = self.viewport_bind_group.clone();
        let frame_graph = resources.frame_graph();
        let foreground = frame_graph.target(frame_graph.foreground(op.stage));
        let fg_result = self.render_segment_to_offscreen(
            &op.segment,
            RenderTarget::sampleable(&foreground.view, &foreground.texture),
            tight_dim,
            surface_format,
            device,
            queue,
            pipelines,
            resources,
            encoder,
        );
        self.attachment_origin = previous_origin;
        self.uniform_size = previous_size;
        self.viewport_bind_group = previous_binding;

        let att_rect = flui_foundation::geometry::Rect::from_xywh(
            self.attachment_origin.x as f64,
            self.attachment_origin.y as f64,
            f64::from(viewport_size.0),
            f64::from(viewport_size.1),
        );
        let draw_bounds = op.device_bounds.intersect(&att_rect).unwrap_or(att_rect);
        let blend_op = AdvancedBlendOp {
            foreground: &foreground.view,
            foreground_sampling: wgpu::FilterMode::Nearest,
            mode: op.mode,
            device_bounds: draw_bounds,
            opacity: 1.0,
            tint: [1.0, 1.0, 1.0],
            src_uv_min: [
                ((draw_bounds.left() - tight_origin.x as f64) / f64::from(tight_dim.0)) as f32,
                ((draw_bounds.top() - tight_origin.y as f64) / f64::from(tight_dim.1)) as f32,
            ],
            src_uv_max: [
                ((draw_bounds.right() - tight_origin.x as f64) / f64::from(tight_dim.0)) as f32,
                ((draw_bounds.bottom() - tight_origin.y as f64) / f64::from(tight_dim.1)) as f32,
            ],
            clip: None,
        };
        let prepared = fg_result.and_then(|()| {
            self.prepare_viewport_binding(device, pipelines, resources)
                .and_then(|()| {
                    self.admit_filter_composite(viewport_size, surface_format, resources)
                })
        });
        if prepared.is_ok() {
            flush_advanced_layer(
                blend_op,
                backdrop_texture,
                target_view,
                surface_format,
                viewport_size,
                &pipelines.advanced_blend,
                resources,
                device,
                encoder,
                Some(&self.viewport_bind_group),
                self.attachment_origin,
            );
        }
        prepared
    }

    /// Render a single [`DrawSegment`] into `destination`, an attachment of
    /// `viewport_size` its caller bound.
    ///
    /// This is the primitive building block used by both:
    /// - `render_filter_input` in `layers/image_filter.rs` (an image filter's input),
    /// - [`Self::flush_advanced_shape`] for a
    ///   [`DrawItem::AdvancedShape`](crate::record::command_ir::DrawItem::AdvancedShape)
    ///   (its foreground texture).
    ///
    /// ## Load operations
    ///
    /// The destination is cleared to `TRANSPARENT` in the segment's first
    /// pass. Only actually-drawn pixels carry non-zero alpha, which is
    /// required for correct premultiplied compositing.
    pub(crate) fn render_segment_to_offscreen(
        &mut self,
        segment: &DrawSegment,
        destination: RenderTarget<'_>,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<()> {
        if self.filter_attachment_depth != 0 {
            resources.admit_foreground_target(viewport_size, surface_format, 1)?;
        }
        self.flush_segment(
            segment,
            viewport_size,
            device,
            queue,
            pipelines,
            resources,
            encoder,
            destination,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        )
    }

    /// Compose the supersample tile mapping into analytic clips. Foreground
    /// filters keep geometry and analytic clips in root space and use the
    /// attachment origin in the viewport binding instead.
    pub(crate) fn remap_segment_clips(
        segment: &mut crate::record::command_ir::DrawSegment,
        origin: (f32, f32),
        scale: (f32, f32),
    ) {
        for entry in segment.clip_table.entries_mut().iter_mut().skip(1) {
            Self::rebase_clip(
                &mut entry.device_to_local,
                &mut entry.local_origin,
                entry.kind,
                origin,
                scale,
            );
        }
        // Tessellated geometry carries its clip on the BATCH, not on instances
        // — and unlike shadows/gradients/images it IS repositioned into a
        // shrunken intermediate (`segment_content_aabb` returns `Some` for a
        // vertices-only segment), so it needs the rebase just as much.
        for batch in &mut segment.tess_batches {
            let mut m = [
                batch.clip.device_to_local[0],
                batch.clip.device_to_local[1],
                batch.clip.device_to_local[2],
                batch.clip.device_to_local[3],
            ];
            let mut t = [
                batch.clip.device_to_local[4],
                batch.clip.device_to_local[5],
                0.0,
                0.0,
            ];
            Self::rebase_clip(&mut m, &mut t, batch.clip.kind, origin, scale);
            batch.clip.device_to_local = [m[0], m[1], m[2], m[3], t[0], t[1]];
        }
    }

    /// Compose a framebuffer rebase into a clip's device-to-local mapping.
    ///
    /// The intermediate's fragments arrive at `p' = (p − origin) · scale`, so
    /// the mapping that used to consume `p` must now consume `p'`:
    ///
    /// ```text
    /// p     = p' / scale + origin
    /// local = M · p + t
    ///       = (M · diag(1/scale)) · p' + (M · origin + t)
    /// ```
    ///
    /// Composing rather than moving the bounds is what makes this exact under
    /// rotation: there is no AABB step to lose the orientation in.
    fn rebase_clip(
        device_to_local: &mut [f32; 4],
        local_origin: &mut [f32; 4],
        clip_kind: [u32; 4],
        origin: (f32, f32),
        scale: (f32, f32),
    ) {
        if clip_kind[0] == 0 {
            return;
        }
        let (origin_x, origin_y) = origin;
        let (scale_x, scale_y) = scale;
        let [a, b, c, d] = *device_to_local;

        // t' = M · origin + t, using the PRE-scale columns.
        local_origin[0] += a * origin_x + c * origin_y;
        local_origin[1] += b * origin_x + d * origin_y;

        // M' = M · diag(1/sx, 1/sy) — scale each column by its own axis.
        if scale_x != 0.0 {
            device_to_local[0] = a / scale_x;
            device_to_local[1] = b / scale_x;
        }
        if scale_y != 0.0 {
            device_to_local[2] = c / scale_y;
            device_to_local[3] = d / scale_y;
        }
    }

    /// Render a pending opacity layer's content into `offscreen_target`.
    ///
    /// Clears `offscreen_target`, an attachment of `viewport_size` its caller
    /// bound, to transparent, then flushes all items in `layer` (including the
    /// `final_segment`) to it.
    ///
    /// The target is sampleable, so a nested advanced-blend layer or
    /// `AdvancedShape` can dst-read it as its backdrop: the pool and the frame
    /// graph make every texture with `TEXTURE_BINDING | COPY_SRC |
    /// RENDER_ATTACHMENT`.
    ///
    /// ## Load operations
    ///
    /// The offscreen clear pass uses `LoadOp::Clear(TRANSPARENT)` so only
    /// actually-drawn pixels contribute to the composite.  All inner render
    /// passes (inside `flush_segment`, `flush_texture_batch*`) use
    /// `LoadOp::Load`, preserving prior offscreen content.
    ///
    /// Text inside the layer is a batch of its segment, so it is flushed
    /// into the offscreen with the segment and composited with the layer.
    pub(crate) fn render_layer_to_offscreen(
        &mut self,
        layer: &mut PendingOpacityLayer,
        offscreen_target: RenderTarget<'_>,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        segment_pool: Option<&mut crate::record::batches::SegmentPool>,
    ) -> Result<()> {
        if self.filter_attachment_depth != 0 {
            resources.admit_foreground_target(viewport_size, surface_format, 1)?;
        }

        self.replay_items(
            &mut layer.items,
            Some(&layer.final_segment),
            &mut crate::replay::ReplayContext {
                viewport_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
            },
            crate::replay::items::ItemRun {
                target: offscreen_target,
                first_load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                pool: segment_pool,
                ahead: None,
            },
        )
    }

    // =========================================================================
    // Opacity-layer composite
    // =========================================================================

    /// Render an opacity layer's content to an offscreen texture and composite
    /// the result onto `main_target` with group opacity.
    ///
    /// Correct group opacity: all children are rendered at full opacity into an
    /// offscreen texture, then the entire texture is composited with the layer's
    /// alpha. This avoids the incorrect per-primitive alpha that would result
    /// from blending each child independently.
    ///
    /// ## Load operations
    ///
    /// - When the first draw is a segment (either `items.first()` is a
    ///   `DrawItem::Segment` or `items` is empty and `final_segment` is
    ///   non-empty), that first segment owns `LoadOp::Clear(TRANSPARENT)`;
    ///   otherwise an initial clear pass clears the offscreen target first.
    /// - Every subsequent render pass uses `LoadOp::Load` so prior content in
    ///   the offscreen target is preserved.
    ///
    /// ## The `texture_batch` in recursion
    ///
    /// `&mut self` serializes the recursion.  Every `flush_texture_batch*`
    /// call drains and clears `self.texture_batch` before returning, so a
    /// depth-N+1 flush cannot leave instances that appear in the depth-N
    /// composite.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, queue, pipelines, resources and encoder are independent borrows of the frame's GPU state that the caller holds as separate locals"
    )]
    pub(crate) fn flush_opacity_layer(
        &mut self,
        mut layer: PendingOpacityLayer,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        main_target: RenderTarget<'_>,
        mut segment_pool: Option<&mut crate::record::batches::SegmentPool>,
    ) -> Result<()> {
        // Zero-size viewports produce no visible pixels; skip GPU work entirely.
        // The UV composite below divides by vp_w/vp_h, so proceeding would push
        // inf/NaN into texture instances.  The pool clamps acquire to 1×1 but
        // the resulting composite would be meaningless.
        let (vp_w, vp_h) = viewport_size;
        let Some((tight_origin, tight_dim)) =
            Self::tight_attachment_bounds(layer.bounds, self.attachment_origin, viewport_size)
        else {
            if let Some(pool) = segment_pool {
                pool.park_segment(layer.final_segment.into_boxed());
            }
            return Ok(());
        };

        let previous_origin = std::mem::replace(&mut self.attachment_origin, tight_origin);
        let previous_size = std::mem::replace(&mut self.uniform_size, tight_dim);
        let previous_binding = self.viewport_bind_group.clone();
        let (content_step, _) = resources.frame_graph().layer(layer.stage);
        let content = resources.frame_graph().target(content_step);
        let content_result = self.render_layer_to_offscreen(
            &mut layer,
            RenderTarget::sampleable(&content.view, &content.texture),
            tight_dim,
            surface_format,
            device,
            queue,
            pipelines,
            resources,
            encoder,
            segment_pool.as_deref_mut(),
        );
        self.attachment_origin = previous_origin;
        self.uniform_size = previous_size;
        self.viewport_bind_group = previous_binding;
        content_result?;

        if self.filter_attachment_depth != 0 && !layer.filters.is_empty() {
            let work = (tight_dim.0 as usize)
                .checked_mul(tight_dim.1 as usize)
                .and_then(|pixels| pixels.checked_mul(layer.filters.len()))
                .ok_or(crate::error::Error::PreparedResourceOverflow)?;
            resources.admit_effect_work(work)?;
            resources.admit_foreground_target(tight_dim, surface_format, layer.filters.len())?;
            let metadata = layer
                .filters
                .len()
                .checked_mul(80)
                .ok_or(crate::error::Error::PreparedResourceOverflow)?;
            resources.reserve_prepared(crate::device::domain::PreparedCost {
                gpu_bytes: metadata,
                cpu_bytes: metadata,
                objects: layer
                    .filters
                    .len()
                    .checked_mul(6)
                    .ok_or(crate::error::Error::PreparedResourceOverflow)?,
            })?;
        }

        let offscreen = fold_layer_filter_chain(
            &layer.filters,
            layer.stage,
            content,
            pipelines,
            resources,
            device,
            encoder,
        );

        let att_rect = flui_foundation::geometry::Rect::from_xywh(
            self.attachment_origin.x as f64,
            self.attachment_origin.y as f64,
            f64::from(vp_w),
            f64::from(vp_h),
        );
        let composite_bounds = layer.bounds.intersect(&att_rect).unwrap_or(att_rect);
        let local_bounds = flui_foundation::geometry::Rect::from_ltrb(
            composite_bounds.left() - tight_origin.x as f64,
            composite_bounds.top() - tight_origin.y as f64,
            composite_bounds.right() - tight_origin.x as f64,
            composite_bounds.bottom() - tight_origin.y as f64,
        );
        let uv = [
            (local_bounds.left() / f64::from(tight_dim.0)) as f32,
            (local_bounds.top() / f64::from(tight_dim.1)) as f32,
            (local_bounds.right() / f64::from(tight_dim.0)) as f32,
            (local_bounds.bottom() / f64::from(tight_dim.1)) as f32,
        ];
        let composite_result = self.composite_group_texture(
            &offscreen.view,
            composite_bounds,
            uv,
            wgpu::FilterMode::Nearest,
            layer.opacity,
            layer.blend,
            layer.composite_clip.as_ref(),
            &layer.final_segment,
            viewport_size,
            surface_format,
            device,
            queue,
            pipelines,
            resources,
            encoder,
            main_target,
            None,
        );
        if let Some(pool) = segment_pool {
            pool.park_segment(layer.final_segment.into_boxed());
        }
        composite_result
    }
}

// ─── Color-filter chain fold ──────────────────────────────────────────────────

/// Folds a [`LayerFilterChain`] over `content` left to right, each filter
/// into the target the frame graph bound to its step of the layer lowered as
/// `stage`, and returns the last target: `content` itself for an empty chain.
///
/// The frame graph aliases the steps, so a chain of any length binds at most
/// two textures of the layer's size beside the content.
///
/// No `_ =>` catch-all arm: a new `LayerFilter` variant fails to compile until
/// it has an arm.
fn fold_layer_filter_chain(
    filters: &LayerFilterChain,
    stage: Option<crate::graph::frame::StageId>,
    content: PassTarget,
    pipelines: &crate::pipelines::set::PipelineSet,
    resources: &mut crate::resources::GpuResources,
    device: &std::sync::Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) -> PassTarget {
    let mut acc = content;
    for (index, filter) in filters.iter().enumerate() {
        let frame_graph = resources.frame_graph();
        let next = frame_graph.target(frame_graph.layer(stage).1[index]);
        match filter {
            LayerFilter::ColorMatrix(matrix_values) => apply_color_matrix(
                *matrix_values,
                &acc.view,
                &next,
                &pipelines.color_matrix,
                resources.uniform_pool_mut(),
                device,
                encoder,
            ),
            LayerFilter::Mode { color, blend_mode } => apply_mode(
                *color,
                *blend_mode,
                &acc.view,
                &next,
                &pipelines.mode,
                resources.uniform_pool_mut(),
                device,
                encoder,
            ),
            LayerFilter::Gamma(direction) => apply_gamma(
                *direction,
                &acc.view,
                &next,
                &pipelines.gamma,
                resources.uniform_pool_mut(),
                device,
                encoder,
            ),
        }
        acc = next;
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tight_attachment_bounds_rejects_empty_and_inverted_fractional_rects() {
        let origin = AttachmentOrigin::ROOT;
        let viewport = (100, 100);
        assert_eq!(
            GpuReplay::tight_attachment_bounds(
                flui_foundation::geometry::Rect::from_ltrb(10.6, 20.6, 10.4, 20.4),
                origin,
                viewport,
            ),
            None,
            "inverted sub-pixel rect must not round outward to a 1x1 attachment"
        );
        assert_eq!(
            GpuReplay::tight_attachment_bounds(
                flui_foundation::geometry::Rect::from_ltrb(10.3, 20.3, 10.3, 30.0),
                origin,
                viewport,
            ),
            None,
            "zero-width fractional rect must not round outward to a 1px-wide attachment"
        );
        assert_eq!(
            GpuReplay::tight_attachment_bounds(
                flui_foundation::geometry::Rect::from_ltrb(10.3, 20.3, 10.7, 20.7),
                origin,
                viewport,
            ),
            Some((AttachmentOrigin::new(10, 20), (1, 1))),
        );
    }
}
