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
        resample::apply_resample,
    },
    graph::PassTarget,
    pipelines::set::PipelineSet,
    record::command_ir::{FilterFrame, ImageFilterPass},
    resources::GpuResources,
};

/// What one pass of a chain reads and writes.
#[derive(Clone, Copy)]
pub(crate) struct ChainStep<'a> {
    /// The pass.
    pub(crate) pass: &'a ImageFilterPass,
    /// The texture the pass before it wrote, over `input`.
    pub(crate) source: &'a wgpu::TextureView,
    /// Where the source holds content, in root pixels: a kernel's `Decal`
    /// edge turns transparent past it and its `Clamp` edge repeats it, and a
    /// resample reads transparency a filter reach past it.
    pub(crate) support: Rect<f64>,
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
pub(crate) struct ChainGpu<'a> {
    pub(crate) pipelines: &'a PipelineSet,
    pub(crate) resources: &'a mut GpuResources,
    pub(crate) device: &'a Arc<wgpu::Device>,
    pub(crate) queue: &'a Arc<wgpu::Queue>,
    pub(crate) encoder: &'a mut crate::frame::encoder::FrameEncoder,
}

/// Encodes `step`. The match has no `_` arm: a new pass kind fails to
/// compile until it has an encoding.
pub(crate) fn apply_chain_step(step: ChainStep<'_>, gpu: ChainGpu<'_>) {
    let ChainStep {
        pass,
        source,
        support,
        input,
        output,
        targets,
        terminal,
    } = step;
    let ChainGpu {
        pipelines,
        resources,
        device,
        queue,
        encoder,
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
        ImageFilterPass::Identity => {}
        ImageFilterPass::Morph { radius, op } => apply_morphology(
            *radius,
            *op,
            source,
            support,
            input.origin,
            input.dim,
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
            source,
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
            source,
            &targets[0],
            &pipelines.color_matrix,
            resources.uniform_pool_mut(),
            device,
            encoder,
        ),
        ImageFilterPass::Projective(pass) => apply_resample(
            pass.map.texel_map(origins.0, origins.1),
            pass.filter,
            source,
            input.dim,
            decal(pass.filter.reach()),
            &targets[0],
            &pipelines.resample,
            resources.uniform_pool_mut(),
            device,
            encoder,
        ),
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
                &pipelines.resample,
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
        }
    }
}
