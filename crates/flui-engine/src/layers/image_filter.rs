//! Replay of a `DrawItem::Filter` on the frame graph (ADR-0429).
//!
//! The filter's content draws into its input transient, each pass of its
//! chain reads the texture the pass before it wrote and writes the next, and
//! the last is composited into the attachment the item draws into. Every
//! texture is a transient the frame lowering declared and bound before
//! replay, so a filter acquires nothing and returns nothing to the pool: its
//! textures alias with every other offscreen stage of the frame.

use std::sync::Arc;

use flui_foundation::geometry::Rect;

use crate::{
    error::Result,
    filters::{
        blur::{BlurEncoder, apply_blur},
        color_matrix::apply_color_matrix,
        lut::{LutGpuEnv, apply_lut},
        morphology::apply_morphology,
        resample::apply_resample,
    },
    frame::RenderTarget,
    graph::PassTarget,
    pipelines::set::PipelineSet,
    record::command_ir::PendingOpacityLayer,
    record::command_ir::{FilterFrame, FilterOp, ImageFilterPass, LayerFilterChain},
    replay::GpuReplay,
    resources::GpuResources,
};

#[expect(
    clippy::too_many_arguments,
    reason = "the replay methods take device, queue, pipelines, resources and encoder as independent borrows of the frame's GPU state that the caller holds as separate locals"
)]
impl GpuReplay {
    /// Replays `op` onto `target`, an attachment of `viewport_size`: its
    /// content into the input, its chain, and the composite of the result.
    pub(crate) fn replay_filter(
        &mut self,
        op: &mut FilterOp,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: RenderTarget<'_>,
        segment_pool: Option<&mut crate::record::batches::SegmentPool>,
    ) -> Result<()> {
        // Admission refuses a frame past the device's texture limit before
        // the frame graph's textures are read; the lowering declares no stage
        // for such a filter.
        resources.admit_foreground_filter(
            op.fb_dim,
            surface_format,
            &op.passes,
            &op.pass_frames,
        )?;
        let (input_step, _) = resources.frame_graph().filter(op.stage);
        let input = resources.frame_graph().target(input_step);
        self.render_filter_input(
            op,
            &input,
            surface_format,
            device,
            queue,
            pipelines,
            resources,
            encoder,
            segment_pool,
        )?;
        let output = Self::apply_image_filter_passes(
            op, input, pipelines, resources, device, queue, encoder,
        )?;

        let out_fb = op.output_fb();
        let dst_rect = op.output_support;
        let uv = [
            ((dst_rect.left() - out_fb.origin.x as f64) / f64::from(out_fb.dim.0)) as f32,
            ((dst_rect.top() - out_fb.origin.y as f64) / f64::from(out_fb.dim.1)) as f32,
            ((dst_rect.right() - out_fb.origin.x as f64) / f64::from(out_fb.dim.0)) as f32,
            ((dst_rect.bottom() - out_fb.origin.y as f64) / f64::from(out_fb.dim.1)) as f32,
        ];
        self.composite_group_texture(
            &output.view,
            dst_rect,
            uv,
            wgpu::FilterMode::Nearest,
            1.0,
            flui_painting::paint::BlendMode::SrcOver,
            op.composite_clip.as_ref(),
            &op.input,
            viewport_size,
            surface_format,
            device,
            queue,
            pipelines,
            resources,
            encoder,
            target,
            None,
        )?;
        tracing::trace!(
            source_support = ?op.source_support,
            input_support = ?op.input_support,
            required_input_bounds = ?op.required_input_bounds,
            fb_origin = ?op.fb_origin,
            fb_dim = ?op.fb_dim,
            pass_count = op.passes.len(),
            "GpuReplay: image filter composited"
        );
        Ok(())
    }

    /// Replay the filter's content in its bounded root-space working domain
    /// into `input`. Each target binding is immutable, so nested effects can
    /// change the attachment without changing bindings already captured by
    /// encoded work. Restores CPU state on refusal.
    fn render_filter_input(
        &mut self,
        op: &mut FilterOp,
        input: &PassTarget,
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        mut segment_pool: Option<&mut crate::record::batches::SegmentPool>,
    ) -> Result<()> {
        let previous_depth = self.filter_attachment_depth;
        self.filter_attachment_depth += 1;
        let previous_origin = std::mem::replace(&mut self.attachment_origin, op.fb_origin);
        let previous_size = std::mem::replace(&mut self.uniform_size, op.fb_dim);
        let previous_binding = self.viewport_bind_group.clone();
        let input_msaa = resources.layer_texture_pool_mut().acquire_msaa(
            op.fb_dim.0,
            op.fb_dim.1,
            surface_format,
            false,
        );
        let destination = RenderTarget::sampleable(input_msaa.view(), &input.view, &input.texture);
        let result = if op.items.is_empty() {
            let res = self.render_segment_to_offscreen(
                &op.input,
                destination,
                op.fb_dim,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
            );
            if let Some(pool) = segment_pool {
                let replacement = op.input.empty_successor();
                let used = std::mem::replace(&mut op.input, replacement.seal());
                pool.park_segment(used.into_boxed());
            }
            res
        } else {
            let mut layer = PendingOpacityLayer {
                items: std::mem::take(&mut op.items),
                final_segment: {
                    let replacement = op.input.empty_successor();
                    std::mem::replace(&mut op.input, replacement.seal())
                },
                opacity: 1.0,
                bounds: op.input_support,
                blend: flui_painting::paint::BlendMode::SrcOver,
                filters: LayerFilterChain::default(),
                composite_clip: None,
                stage: None,
            };
            let res = self.render_layer_to_offscreen(
                &mut layer,
                destination,
                op.fb_dim,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
                segment_pool.as_deref_mut(),
            );
            if let Some(pool) = segment_pool {
                pool.park_segment(layer.final_segment.into_boxed());
            }
            res
        };
        self.filter_attachment_depth = previous_depth;
        self.attachment_origin = previous_origin;
        self.uniform_size = previous_size;
        self.viewport_bind_group = previous_binding;
        resources.layer_texture_pool_mut().release(input_msaa);
        result
    }

    /// Applies `op`'s passes to `input` left to right, each into the targets
    /// the frame graph bound to its steps, and returns the last target.
    ///
    /// - `op.input_support`: AABB of the content in physical pixels; the
    ///   morphology and blur passes decal samples outside it to the neutral
    ///   element rather than the clamped edge texel.
    /// - `op.fb_origin` and `op.fb_dim`: the integer-aligned frame of the
    ///   input; a stationary pass's targets share it, and a `Resample` or
    ///   `Projective` pass moves to the frame `op.pass_frames` gives it. The
    ///   `texture_size` uniform of blur and morphology is the integer frame
    ///   size.
    ///
    /// The match has no `_ =>` arm: a new pass kind fails to compile until it
    /// has one.
    fn apply_image_filter_passes(
        op: &FilterOp,
        input: PassTarget,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<PassTarget> {
        let mut cur_origin = op.fb_origin;
        let mut cur_dim = op.fb_dim;
        let mut support = op.input_support;
        let mut acc = input;
        for (idx, pass) in op.passes.iter().enumerate() {
            let next_fb = op.pass_frames.get(idx).copied().unwrap_or(FilterFrame {
                origin: cur_origin,
                dim: cur_dim,
            });
            let targets: smallvec::SmallVec<[PassTarget; 10]> = {
                let (_, steps) = resources.frame_graph().filter(op.stage);
                steps
                    .pass(idx)
                    .iter()
                    .map(|&step| resources.frame_graph().target(step))
                    .collect()
            };
            match pass {
                ImageFilterPass::Identity => {}
                ImageFilterPass::Morph { radius, op: morph } => apply_morphology(
                    *radius,
                    *morph,
                    &acc.view,
                    support,
                    cur_origin,
                    cur_dim,
                    &pipelines.morphology,
                    [&targets[0], &targets[1]],
                    resources.uniform_pool_mut(),
                    device,
                    encoder,
                ),
                ImageFilterPass::Blur {
                    sigma_x,
                    sigma_y,
                    tile_mode,
                } => {
                    let (_, uniform_pool, profiler) = resources.frame_graph_parts_mut();
                    apply_blur(
                        *sigma_x,
                        *sigma_y,
                        *tile_mode,
                        &acc.view,
                        support,
                        cur_origin,
                        cur_dim,
                        &targets,
                        BlurEncoder {
                            pipeline: &pipelines.blur,
                            uniform_pool,
                            profiler,
                            device,
                            encoder,
                        },
                    );
                }
                ImageFilterPass::Lut(lut) => apply_lut(
                    lut,
                    &acc.view,
                    &targets[0],
                    &pipelines.lut,
                    LutGpuEnv {
                        resources,
                        device,
                        queue,
                        encoder,
                    },
                ),
                ImageFilterPass::ColorMatrix(matrix) => apply_color_matrix(
                    *matrix,
                    &acc.view,
                    &targets[0],
                    &pipelines.color_matrix,
                    resources.uniform_pool_mut(),
                    device,
                    encoder,
                ),
                ImageFilterPass::Projective(pass) => {
                    let src_origin = glam::DVec2::new(cur_origin.x as f64, cur_origin.y as f64);
                    let dst_origin =
                        glam::DVec2::new(next_fb.origin.x as f64, next_fb.origin.y as f64);
                    let reach = pass.filter.reach();
                    let decal = if support.is_empty() {
                        Rect::ZERO
                    } else {
                        Rect::from_ltrb(
                            support.left() - src_origin.x - reach,
                            support.top() - src_origin.y - reach,
                            support.right() - src_origin.x + reach,
                            support.bottom() - src_origin.y + reach,
                        )
                    };
                    apply_resample(
                        pass.map.texel_map(src_origin, dst_origin),
                        pass.filter,
                        &acc.view,
                        cur_dim,
                        decal,
                        &targets[0],
                        &pipelines.resample,
                        resources.uniform_pool_mut(),
                        device,
                        encoder,
                    );
                }
                ImageFilterPass::Resample { map, filter } => {
                    let src_origin = glam::DVec2::new(cur_origin.x as f64, cur_origin.y as f64);
                    let dst_origin =
                        glam::DVec2::new(next_fb.origin.x as f64, next_fb.origin.y as f64);
                    let texel_map = glam::DAffine2::from_translation(-src_origin)
                        * *map
                        * glam::DAffine2::from_translation(dst_origin);
                    let reach = filter.reach();
                    let decal = if support.is_empty() {
                        Rect::ZERO
                    } else {
                        Rect::from_ltrb(
                            support.left() - src_origin.x - reach,
                            support.top() - src_origin.y - reach,
                            support.right() - src_origin.x + reach,
                            support.bottom() - src_origin.y + reach,
                        )
                    };
                    apply_resample(
                        glam::DMat3::from(texel_map),
                        *filter,
                        &acc.view,
                        cur_dim,
                        decal,
                        &targets[0],
                        &pipelines.resample,
                        resources.uniform_pool_mut(),
                        device,
                        encoder,
                    );
                }
            }
            if let Some(last) = targets.into_iter().last() {
                acc = last;
            }
            cur_origin = next_fb.origin;
            cur_dim = next_fb.dim;
            let frame = Rect::from_xywh(
                cur_origin.x as f64,
                cur_origin.y as f64,
                f64::from(cur_dim.0),
                f64::from(cur_dim.1),
            );
            support = if support.is_empty() {
                Rect::ZERO
            } else {
                pass.output_support(support)?
                    .intersect(&frame)
                    .unwrap_or_default()
            };
            if matches!(pass, ImageFilterPass::ColorMatrix(matrix) if matrix[19] > 0.0)
                || matches!(pass, ImageFilterPass::Lut(lut) if lut.modifies_transparent_black())
                || matches!(
                    pass,
                    ImageFilterPass::Blur { tile_mode, .. }
                        if *tile_mode != flui_painting::paint::TileMode::Decal
                )
            {
                support = frame;
            }
        }
        Ok(acc)
    }
}
