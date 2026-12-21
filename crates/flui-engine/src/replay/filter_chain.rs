//! One step of a device filter chain encoded into the targets the frame
//! graph bound to it: the one encoding a layer filter's chain and a backdrop's
//! chain share (ADR-0468 §2).

use std::sync::Arc;

use flui_foundation::geometry::Rect;

use crate::{
    filters::{
        blur::{BlurEncoder, BlurTerminal, apply_blur_with_terminal},
        color_matrix::apply_color_matrix,
        lut::{LutGpuEnv, apply_lut},
        morphology::apply_morphology,
        program::apply_program_filter,
        resample::apply_resample,
    },
    graph::PassTarget,
    record::command_ir::{FilterFrame, ImageFilterPass},
    replay::pipeline_set::PipelineSet,
    resources::GpuResources,
};

/// What one pass of a chain reads and writes.
#[derive(Clone, Copy)]
pub(crate) struct Step<'a> {
    /// The pass.
    pub(crate) pass: &'a ImageFilterPass,
    /// The texture the pass before it wrote, over `input`.
    pub(crate) source: &'a wgpu::TextureView,
    /// Where the source holds content, in root pixels: a kernel's `Decal`
    /// edge turns transparent past it and its `Clamp` edge repeats it, and a
    /// resample reads transparency a filter reach past it.
    pub(crate) support: Rect<f64>,
    /// Unclipped node content bounds in root pixels, for `ImageFilter::Program`
    /// `uv` normalisation and output restriction (ADR-0467 §2).
    pub(crate) content_bounds: Rect<f64>,
    /// The frame the source covers.
    pub(crate) input: FilterFrame,
    /// The frame the pass writes: `input` unless the pass moves its content.
    pub(crate) output: FilterFrame,
    /// The targets the frame graph bound to the pass, in its order.
    pub(crate) targets: &'a [PassTarget],
    /// The resolution a blur's last pass writes.
    pub(crate) terminal: BlurTerminal,
}

/// The GPU borrows a chain step encodes through.
pub(crate) struct Gpu<'a> {
    pub(crate) pipelines: &'a mut PipelineSet,
    pub(crate) resources: &'a mut GpuResources,
    pub(crate) replay_resources: &'a mut crate::replay::ReplayResources,
    pub(crate) device: &'a Arc<wgpu::Device>,
    pub(crate) queue: &'a Arc<wgpu::Queue>,
    pub(crate) encoder: &'a mut crate::device::encoder::FrameEncoder,
    pub(crate) viewport_bind_group: &'a wgpu::BindGroup,
    pub(crate) clip_table_bind_group: &'a wgpu::BindGroup,
}

/// Encodes `step`. Returns `false` if a program pass failed closed (ADR-0467 §3).
/// The match has no `_` arm: a new pass kind fails to compile until it has an encoding.
pub(crate) fn apply(step: Step<'_>, gpu: Gpu<'_>) -> bool {
    let Step {
        pass,
        source,
        support,
        content_bounds,
        input,
        output,
        targets,
        terminal,
    } = step;
    let Gpu {
        pipelines,
        resources,
        replay_resources,
        device,
        queue,
        encoder,
        viewport_bind_group,
        clip_table_bind_group,
    } = gpu;
    // A resample reads transparency past its support's filter reach, in
    // texels of its source.
    let decal = |reach: f64| {
        if support.is_empty() {
            Rect::ZERO
        } else {
            let (x, y) = (input.origin.x as f64, input.origin.y as f64);
            Rect::from_ltrb(
                support.left() - x - reach,
                support.top() - y - reach,
                support.right() - x + reach,
                support.bottom() - y + reach,
            )
        }
    };
    let origins = (
        glam::DVec2::new(input.origin.x as f64, input.origin.y as f64),
        glam::DVec2::new(output.origin.x as f64, output.origin.y as f64),
    );
    match pass {
        ImageFilterPass::Identity => true,
        ImageFilterPass::Morph { radius, op } => {
            apply_morphology(
                *radius,
                *op,
                source,
                support,
                input.origin,
                input.dim,
                &pipelines.filters().morphology,
                [&targets[0], &targets[1]],
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
            true
        }
        ImageFilterPass::Blur {
            sigma_x,
            sigma_y,
            tile_mode,
        } => {
            let (uniform_pool, profiler) = resources.pools_mut();
            apply_blur_with_terminal(
                *sigma_x,
                *sigma_y,
                *tile_mode,
                source,
                support,
                input.origin,
                input.dim,
                targets,
                terminal,
                BlurEncoder {
                    pipeline: &pipelines.filters().blur,
                    uniform_pool,
                    profiler,
                    device,
                    encoder,
                },
            );
            true
        }
        ImageFilterPass::Lut(lut) => {
            apply_lut(
                lut,
                source,
                &targets[0],
                &pipelines.filters().lut,
                LutGpuEnv {
                    luts: replay_resources.luts_mut(),
                    resources,
                    device,
                    queue,
                    encoder,
                },
            );
            true
        }
        ImageFilterPass::ColorMatrix(matrix) => {
            apply_color_matrix(
                *matrix,
                source,
                &targets[0],
                &pipelines.filters().color_matrix,
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
            true
        }
        ImageFilterPass::Projective(pass) => {
            apply_resample(
                pass.map.texel_map(origins.0, origins.1),
                pass.filter,
                source,
                input.dim,
                decal(pass.filter.reach()),
                &targets[0],
                &pipelines.filters().resample,
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
            true
        }
        ImageFilterPass::Resample { map, filter } => {
            let texel_map = glam::DAffine2::from_translation(-origins.0)
                * *map
                * glam::DAffine2::from_translation(origins.1);
            apply_resample(
                glam::DMat3::from(texel_map),
                *filter,
                source,
                input.dim,
                decal(filter.reach()),
                &targets[0],
                &pipelines.filters().resample,
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
            true
        }
        ImageFilterPass::Program(pass) => apply_program_filter(
            pass,
            source,
            support,
            content_bounds,
            input,
            output,
            &targets[0],
            pipelines.fragment_programs_on(device),
            resources,
            device,
            encoder,
            viewport_bind_group,
            clip_table_bind_group,
        ),
    }
}
