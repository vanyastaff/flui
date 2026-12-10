//! Offscreen-layer render helpers for opacity and compositing layers.
//!
//! This module provides three `GpuReplay` methods:
//!
//! - `GpuReplay::render_segment_to_offscreen` renders a single
//!   `DrawSegment` into the destination its caller bound.  Used by the
//!   `DrawItem::AdvancedShape` arm in `submit` to build the foreground for
//!   `flush_advanced_layer`.
//!
//! - `GpuReplay::render_layer_to_offscreen` renders all items in a
//!   `PendingOpacityLayer` (including its `final_segment`) into the texture
//!   its caller bound.  Called by `GpuReplay::flush_opacity_layer`.  It flushes the
//!   layer's full draw-item list (not a single segment), so it keeps its own
//!   `LoadOp::Clear(TRANSPARENT)` pass rather than delegating to
//!   `render_segment_to_offscreen`; both paths use the identical
//!   clear-then-`LoadOp::Load` sequence.
//!
//! - `GpuReplay::flush_opacity_layer` — composite a rendered layer onto the
//!   main surface, dispatching to the advanced-blend path or the premultiplied
//!   SrcOver path as appropriate.
//!
//! ## Invariants preserved from `flush_opacity_layer`
//!
//! - **R1** — arm order (Segment / Backdrop / OpacityLayer /
//!   AdvancedShape) is load-bearing; it is preserved verbatim.
//! - **R2** — `texture_batch` drain: every `flush_texture_batch*` call drains
//!   and clears `self.texture_batch` before returning so depth-N+1 content
//!   cannot leak into depth-N.
//! - **R3** — `LoadOp::Clear(TRANSPARENT)` on every offscreen pass; all inner
//!   passes use `LoadOp::Load`.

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
    record::command_ir::{
        DrawItem, DrawSegment, LayerFilter, LayerFilterChain, PendingOpacityLayer,
    },
    replay::GpuReplay,
    resources::GpuResources,
    resources::texture_pool::PooledTexture,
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

    /// Renders an `AdvancedShapeOp` into a tight offscreen foreground texture
    /// sized to `op.device_bounds ∩ attachment` and composites it via
    /// `flush_advanced_layer`.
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
        let foreground =
            resources
                .layer_texture_pool_mut()
                .acquire(tight_dim.0, tight_dim.1, surface_format);
        let fg_result = self.render_segment_to_offscreen(
            &op.segment,
            RenderTarget::sampleable(foreground.view(), foreground.texture()),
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
            foreground: foreground.view(),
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
        resources.layer_texture_pool_mut().release(foreground);
        prepared
    }

    /// Render a single [`DrawSegment`] into `destination`, an attachment of
    /// `viewport_size` its caller bound.
    ///
    /// This is the primitive building block used by both:
    /// - `render_filter_input` in `layers/image_filter.rs` (an image filter's input),
    /// - [`GpuReplay::submit`] for [`DrawItem::AdvancedShape`] (foreground texture).
    ///
    /// ## R3 — `LoadOp` correctness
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
        // shrunken intermediate (`content_aabb` returns `Some` for a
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

    /// Render a pending opacity layer's content to a pooled offscreen texture.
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
    /// ## R3 — `LoadOp` correctness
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
    ) -> Result<()> {
        if self.filter_attachment_depth != 0 {
            resources.admit_foreground_target(viewport_size, surface_format, 1)?;
        }

        // R3: Clear the offscreen target to fully transparent BEFORE drawing
        // any layer content. When the first item is a `DrawItem::Segment`, it
        // owns `LoadOp::Clear(TRANSPARENT)` in its first render pass, avoiding
        // an empty clear-only render pass on every opacity/mask layer.
        let mut pending_clear = true;
        let first_is_segment = matches!(layer.items.first(), Some(DrawItem::Segment(_)));
        if !first_is_segment {
            let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Opacity Layer Clear Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: offscreen_target.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pending_clear = false;
        }

        // Flush all inner draw items to the offscreen texture.
        // R1: arm order is preserved (Segment / Backdrop / OpacityLayer
        //     / AdvancedShape).
        // This offscreen is its own attachment: groups capture it afresh.
        let mut snapshots = crate::painter::BackdropSnapshots::default();
        let loop_res = (|| -> Result<()> {
            for item in layer.items.drain(..) {
                match item {
                    DrawItem::Backdrop(op) => self.replay_backdrop(
                        &op,
                        viewport_size,
                        surface_format,
                        device,
                        queue,
                        pipelines,
                        resources,
                        encoder,
                        offscreen_target,
                        &mut snapshots,
                    )?,
                    DrawItem::Segment(seg) => {
                        let load_op = if std::mem::take(&mut pending_clear) {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        } else {
                            wgpu::LoadOp::Load
                        };
                        self.flush_segment(
                            &seg,
                            viewport_size,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                            offscreen_target,
                            load_op,
                        )?;
                    }
                    DrawItem::OpacityLayer(nested) => {
                        // Recursively handle nested opacity layers.
                        // R2: &mut self serializes access to texture_batch.
                        self.flush_opacity_layer(
                            nested,
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                            offscreen_target,
                        )?;
                    }
                    DrawItem::AdvancedShape(op) => {
                        if let Some(backdrop_texture) = offscreen_target.texture {
                            self.flush_advanced_shape(
                                &op,
                                backdrop_texture,
                                offscreen_target.view,
                                viewport_size,
                                surface_format,
                                device,
                                queue,
                                pipelines,
                                resources,
                                encoder,
                            )?;
                            tracing::trace!(
                                mode = ?op.mode,
                                bounds = ?op.device_bounds,
                                "GpuReplay: advanced shape composited onto layer offscreen"
                            );
                        } else {
                            tracing::warn!(
                                mode = ?op.mode,
                                "Advanced shape inside layer: offscreen target lacks COPY_SRC; \
                                 falling back to SrcOver (invariant violation - pool textures \
                                 should always have COPY_SRC)"
                            );
                            self.flush_segment(
                                &op.segment,
                                viewport_size,
                                device,
                                queue,
                                pipelines,
                                resources,
                                encoder,
                                offscreen_target,
                                wgpu::LoadOp::Load,
                            )?;
                        }
                    }
                    DrawItem::PathShadow(op) => {
                        let mut ctx = crate::replay::ReplayContext {
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                        };
                        self.render_path_shadow(&op, &mut ctx, offscreen_target)?;
                    }
                    DrawItem::ShaderFill(op) => {
                        let mut ctx = crate::replay::ReplayContext {
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                        };
                        self.replay_shader_fill(&op, &mut ctx, offscreen_target)?;
                    }
                    DrawItem::Spatial(mut op) => {
                        let mut ctx = crate::replay::ReplayContext {
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                        };
                        self.replay_spatial(&mut op, None, &mut ctx, offscreen_target)?;
                    }
                    DrawItem::Filter(mut op) => self.replay_filter(
                        &mut op,
                        viewport_size,
                        surface_format,
                        device,
                        queue,
                        pipelines,
                        resources,
                        encoder,
                        offscreen_target,
                    )?,
                    DrawItem::SsaaPath(op) => {
                        self.render_ssaa_path(
                            &op,
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                            offscreen_target.view,
                            offscreen_target.texture,
                        )?;
                        tracing::trace!(
                            mode = ?op.blend,
                            bounds = ?op.device_bounds,
                            "GpuReplay: SSAA path tile composited onto layer offscreen"
                        );
                    }
                }
            }
            if !layer.final_segment.is_empty() {
                self.flush_segment(
                    &layer.final_segment,
                    viewport_size,
                    device,
                    queue,
                    pipelines,
                    resources,
                    encoder,
                    offscreen_target,
                    wgpu::LoadOp::Load,
                )?;
            }
            Ok(())
        })();
        snapshots.release(resources.layer_texture_pool_mut());
        loop_res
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
    /// ## R3 — LoadOp correctness
    ///
    /// - The offscreen clear pass uses `LoadOp::Clear(TRANSPARENT)` so only
    ///   actually-drawn pixels contribute to the composite.
    /// - All other render passes (flush_segment, flush_texture_batch) use
    ///   `LoadOp::Load` — preserving prior content in the target.
    ///   A Clear↔Load swap here would blank or ghost a layer.
    ///
    /// ## R2 — `texture_batch` invariant in recursion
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
    ) -> Result<()> {
        // Zero-size viewports produce no visible pixels; skip GPU work entirely.
        // The UV composite below divides by vp_w/vp_h, so proceeding would push
        // inf/NaN into texture instances.  The pool clamps acquire to 1×1 but
        // the resulting composite would be meaningless.
        let (vp_w, vp_h) = viewport_size;
        let Some((tight_origin, tight_dim)) =
            Self::tight_attachment_bounds(layer.bounds, self.attachment_origin, viewport_size)
        else {
            return Ok(());
        };

        let previous_origin = std::mem::replace(&mut self.attachment_origin, tight_origin);
        let previous_size = std::mem::replace(&mut self.uniform_size, tight_dim);
        let previous_binding = self.viewport_bind_group.clone();
        let layer_tex =
            resources
                .layer_texture_pool_mut()
                .acquire(tight_dim.0, tight_dim.1, surface_format);
        let layer_tex_result = self.render_layer_to_offscreen(
            &mut layer,
            RenderTarget::sampleable(layer_tex.view(), layer_tex.texture()),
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
        if let Err(err) = layer_tex_result {
            resources.layer_texture_pool_mut().release(layer_tex);
            return Err(err);
        }

        if self.filter_attachment_depth != 0 && !layer.filters.is_empty() {
            let filter_res = (|| -> Result<()> {
                let work = (tight_dim.0 as usize)
                    .checked_mul(tight_dim.1 as usize)
                    .and_then(|pixels| pixels.checked_mul(layer.filters.len()))
                    .ok_or(crate::error::Error::PreparedResourceOverflow)?;
                resources.admit_effect_work(work)?;
                resources.admit_foreground_target(
                    tight_dim,
                    surface_format,
                    layer.filters.len(),
                )?;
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
                })
            })();
            if let Err(err) = filter_res {
                resources.layer_texture_pool_mut().release(layer_tex);
                return Err(err);
            }
        }

        let offscreen = fold_layer_filter_chain(
            &layer.filters,
            layer_tex,
            tight_dim,
            surface_format,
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
        let composited = self.composite_group_texture(
            offscreen.view(),
            composite_bounds,
            uv,
            wgpu::FilterMode::Nearest,
            layer.opacity,
            layer.tint_rgb,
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
        resources.layer_texture_pool_mut().release(offscreen);
        composited
    }
}

// ─── Color-filter chain fold ──────────────────────────────────────────────────

/// Fold a [`LayerFilterChain`] over `input_tex` left-to-right.
///
/// ## Fast-path (empty chain)
///
/// Returns `input_tex` by value with zero extra pool acquire — a bit-exact alias
/// of the pre-fold path (PERF-GATE: zero-acquire on the common path).
///
/// ## Non-empty chain (ping-pong)
///
/// Each pass acquires its own destination texture, reads `acc` as source, then
/// releases the prior texture to the pool before `acc = next`. At most 2 live textures
/// at any instant regardless of chain length N.
///
/// ## Exhaustiveness discipline
///
/// No `_ =>` catch-all arm: a new `LayerFilter` variant fails to compile until it
/// has an arm.
#[expect(
    clippy::too_many_arguments,
    reason = "pipelines, resources, device and encoder are independent borrows of the frame's GPU state that the caller holds as separate locals"
)]
fn fold_layer_filter_chain(
    filters: &LayerFilterChain,
    input_tex: PooledTexture,
    viewport_size: (u32, u32),
    surface_format: wgpu::TextureFormat,
    pipelines: &crate::pipelines::set::PipelineSet,
    resources: &mut crate::resources::GpuResources,
    device: &std::sync::Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) -> PooledTexture {
    if filters.is_empty() {
        return input_tex;
    }
    let mut acc = input_tex;
    for filter in filters {
        let next = match filter {
            LayerFilter::ColorMatrix(matrix_values) => {
                tracing::trace!("fold_layer_filter_chain: applying ColorMatrix pass");
                let next = resources.layer_texture_pool_mut().acquire(
                    viewport_size.0,
                    viewport_size.1,
                    surface_format,
                );
                apply_color_matrix(
                    *matrix_values,
                    acc.view(),
                    &PassTarget::pooled(&next),
                    &pipelines.color_matrix,
                    resources.uniform_pool_mut(),
                    device,
                    encoder,
                );
                next
            }
            LayerFilter::Mode { color, blend_mode } => {
                tracing::trace!(
                    blend_mode = ?blend_mode,
                    "fold_layer_filter_chain: applying Mode pass"
                );
                apply_mode(
                    *color,
                    *blend_mode,
                    &acc,
                    viewport_size,
                    surface_format,
                    &pipelines.mode,
                    resources,
                    device,
                    encoder,
                )
            }
            LayerFilter::Gamma(direction) => {
                tracing::trace!(
                    direction = ?direction,
                    "fold_layer_filter_chain: applying Gamma pass"
                );
                apply_gamma(
                    *direction,
                    &acc,
                    viewport_size,
                    surface_format,
                    &pipelines.gamma,
                    resources,
                    device,
                    encoder,
                )
            }
        };
        let prev = std::mem::replace(&mut acc, next);
        resources.layer_texture_pool_mut().release(prev);
    }
    acc
}
