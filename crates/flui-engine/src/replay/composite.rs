//! Group coverage belongs to the finished effect, not its isolated input.
use super::GpuReplay;
use crate::{
    device::RenderTarget,
    error::{Error, Result},
    filters::advanced_blend::{AdvancedBlendOp, flush_advanced_layer},
    record::clip_chain::ClipChain,
    record::command_ir::{DrawSegment, GroupClip},
    replay::pipeline_set::PipelineSet,
    resources::GpuResources,
};
use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;
use std::sync::Arc;

/// Geometry, sampling, tint, blend mode, and clip parameters for compositing
/// an offscreen group texture onto a target.
#[derive(Clone, Copy)]
pub(crate) struct GroupCompositeSpec<'a> {
    pub bounds: Rect<f64>,
    pub uv: [f32; 4],
    pub foreground_sampling: wgpu::FilterMode,
    pub opacity: f32,
    pub tint: [f32; 3],
    pub mode: BlendMode,
    pub clip: Option<&'a GroupClip>,
    pub attachment_to_root: [f64; 6],
    pub scissor: crate::record::command_ir::ScissorRect,
    pub foreground_is_coverage: bool,
}

impl GpuReplay {
    #[expect(
        clippy::too_many_arguments,
        reason = "the sampling, opacity and clip of one group composite are independent values, and the GPU handles are separate borrows of the frame state"
    )]
    pub(crate) fn composite_group_texture(
        &mut self,
        texture: &wgpu::TextureView,
        bounds: Rect<f64>,
        uv: [f32; 4],
        foreground_sampling: wgpu::FilterMode,
        opacity: f32,
        mode: BlendMode,
        clip: Option<&GroupClip>,
        context: &DrawSegment,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        replay_resources: &mut crate::replay::ReplayResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        target: RenderTarget<'_>,
        scissor: crate::record::command_ir::ScissorRect,
    ) -> Result<()> {
        self.composite_group_texture_mapped(
            texture,
            GroupCompositeSpec {
                bounds,
                uv,
                foreground_sampling,
                opacity,
                tint: [1.0; 3],
                mode,
                clip,
                attachment_to_root: context.attachment_to_root,
                scissor,
                foreground_is_coverage: false,
            },
            &mut crate::replay::ReplayContext {
                viewport_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                replay_resources,
                path_cache: None,
                encoder,
            },
            target,
        )
    }

    pub(crate) fn composite_group_texture_mapped(
        &mut self,
        texture: &wgpu::TextureView,
        spec: GroupCompositeSpec<'_>,
        ctx: &mut crate::replay::ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let GroupCompositeSpec {
            bounds,
            uv,
            foreground_sampling,
            opacity,
            tint,
            mode,
            clip,
            attachment_to_root,
            scissor,
            foreground_is_coverage,
        } = spec;
        let viewport_size = ctx.viewport_size;
        let surface_format = ctx.surface_format;
        let crate::replay::ReplayContext {
            device,
            queue,
            pipelines,
            resources,
            replay_resources,
            encoder,
            ..
        } = ctx;
        let device = *device;
        let queue = *queue;
        let pipelines: &mut PipelineSet = pipelines;
        let resources: &mut GpuResources = resources;
        let encoder: &mut crate::device::encoder::FrameEncoder = encoder;
        let (bounds, uv) = if let Some(scissor) = scissor {
            let cut = scissor.bounds();
            let Some(cropped) = bounds.intersect(&cut).filter(|rect| !rect.is_empty()) else {
                return Ok(());
            };
            let fractions = [
                ((cropped.left() - bounds.left()) / bounds.width()) as f32,
                ((cropped.top() - bounds.top()) / bounds.height()) as f32,
                ((cropped.right() - bounds.left()) / bounds.width()) as f32,
                ((cropped.bottom() - bounds.top()) / bounds.height()) as f32,
            ];
            let du = uv[2] - uv[0];
            let dv = uv[3] - uv[1];
            (
                cropped,
                [
                    uv[0] + du * fractions[0],
                    uv[1] + dv * fractions[1],
                    uv[0] + du * fractions[2],
                    uv[1] + dv * fractions[3],
                ],
            )
        } else {
            (bounds, uv)
        };
        if bounds.is_empty() {
            return Ok(());
        }
        let unclipped = ClipChain::default();
        let chain = clip.map_or(&unclipped, |clip| &clip.chain);
        // Freeze the composite in its attachment coordinate system. A managed
        // resize can leave the recorder's viewport different from this target.
        let previous_uniform_size = std::mem::replace(&mut self.uniform_size, viewport_size);
        // A group's chain already holds its inherited scissor (the damage
        // among it) as a leaf, so the chain's own bounds crop this mask.
        let binding = self.prepare_clip_binding_with_mapping(
            attachment_to_root,
            false,
            chain,
            false,
            super::clip::MaskFootprint::from_scissor(None, viewport_size, self.attachment_origin),
            viewport_size,
            device,
            pipelines,
            resources,
            encoder,
        );
        self.uniform_size = previous_uniform_size;
        self.viewport_bind_group = binding?;
        // With fractional coverage these modes cannot express
        // mix(destination, blend(source, destination), coverage) by folding
        // coverage into source alpha. Binary masks instead discard the outside
        // and use fixed-function blending, including on view-only targets.
        let reads_destination = mode.is_advanced()
            || ((foreground_is_coverage || chain.has_antialias())
                && crate::pipelines::variants::coverage_must_not_fold(mode));
        let composite_result = if reads_destination {
            (|| -> Result<()> {
                let Some(destination) = target.texture else {
                    return Err(Error::CompositeBackdropUnavailable);
                };
                self.admit_filter_composite(viewport_size, resources)?;
                // The copy of the destination is a loan of the layer pool,
                // which the memory ledger counts.
                resources.reserve_prepared(crate::device::domain::PreparedCost::objects(2))?;
                let op = AdvancedBlendOp {
                    foreground: texture,
                    foreground_sampling,
                    mode,
                    device_bounds: bounds,
                    opacity,
                    tint,
                    src_uv_min: [uv[0], uv[1]],
                    src_uv_max: [uv[2], uv[3]],
                    clip: None,
                    foreground_is_coverage,
                };
                pipelines.ensure_filters(device);
                flush_advanced_layer(
                    op,
                    destination,
                    target,
                    surface_format,
                    viewport_size,
                    &pipelines.filters().advanced_blend,
                    resources,
                    device,
                    encoder,
                    Some(&self.viewport_bind_group),
                    self.attachment_origin,
                );
                Ok(())
            })()
        } else {
            let o = opacity.clamp(0.0, 1.0);
            let instance = crate::record::instancing::TextureInstance::with_uv_tint_f32(
                bounds,
                uv,
                [tint[0] * o, tint[1] * o, tint[2] * o, o],
            );
            let _ = self.texture_batch.add(instance);
            self.flush_texture_batch_premultiplied_with_mode_and_clip(
                crate::replay::TextureBatchDraw {
                    mode,
                    target,
                    texture_view: texture,
                    range: None,
                    sampling: crate::replay::BatchSampling::composite(foreground_sampling),
                    scissor,
                },
                None,
                &mut crate::replay::ReplayContext {
                    viewport_size,
                    surface_format,
                    device,
                    queue,
                    pipelines,
                    resources,
                    replay_resources,
                    path_cache: None,
                    encoder,
                },
            );
            Ok(())
        };
        if !chain.is_unclipped()
            && let Ok(unclipped_bg) = self.prepare_unclipped_binding(device, pipelines, resources)
        {
            self.viewport_bind_group = unclipped_bg;
        }
        composite_result
    }
}
