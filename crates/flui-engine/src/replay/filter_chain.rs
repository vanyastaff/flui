//! One step of a device filter chain encoded into the targets the frame
//! graph bound to it: the one encoding a layer filter's chain and a backdrop's
//! chain share (ADR-0468 §2).

use flui_foundation::geometry::Rect;

use crate::{
    filters::{
        blur::{BlurEncoder, apply_blur},
        color_matrix::apply_color_matrix,
        lut::{LutGpuEnv, apply_lut},
        morphology::apply_morphology,
        program::apply_program_filter,
        resample::apply_resample,
    },
    graph::PassTarget,
    record::{
        blur_plan::{BlurPlan, Texels},
        command_ir::{ChainStep, ImageFilterPass, blur_kernel},
        morph_plan::MorphPlan,
        resample::ResamplePlan,
    },
    replay::ReplayContext,
};

/// One pass of a chain and what it draws with.
#[derive(Clone, Copy)]
pub(crate) struct Pass<'a> {
    /// What it does.
    pub(crate) filter: &'a ImageFilterPass,
    /// What it reads and writes, in root pixels.
    pub(crate) step: ChainStep,
    /// The texture the pass before it wrote, over `step.input`.
    pub(crate) source: &'a wgpu::TextureView,
    /// Unclipped node content bounds in root pixels, for `ImageFilter::Program`
    /// `uv` normalisation and output restriction (ADR-0467 §2).
    pub(crate) content_bounds: Rect<f64>,
    /// The targets the frame graph bound to the pass, in its order.
    pub(crate) targets: &'a [PassTarget],
}

/// The GPU borrows a chain step encodes through.
pub(crate) struct Gpu<'a> {
    pub(crate) ctx: ReplayContext<'a>,
    pub(crate) viewport_bind_group: &'a wgpu::BindGroup,
}

/// Encodes `pass` and returns the texels its last target holds, `None` if a
/// program pass failed closed (ADR-0467 §3). The match has no `_` arm: a new
/// pass kind fails to compile until it has an encoding.
pub(crate) fn apply(pass: Pass<'_>, gpu: Gpu<'_>) -> Option<Texels> {
    let Pass {
        filter,
        step,
        source,
        content_bounds,
        targets,
    } = pass;
    let ChainStep {
        support,
        input,
        output,
        ..
    } = step;
    let Gpu {
        ctx:
            ReplayContext {
                pipelines,
                resources,
                replay_resources,
                device,
                queue,
                encoder,
                ..
            },
        viewport_bind_group,
    } = gpu;
    match filter {
        ImageFilterPass::Morph { radius, op } => {
            apply_morphology(
                &MorphPlan::new(*radius),
                *op,
                source,
                support,
                input,
                pipelines.filters(device).morphology(),
                targets,
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
        }
        ImageFilterPass::Blur {
            sigma_x,
            sigma_y,
            correlation,
            tile_mode,
        } => {
            let uniform_pool = resources.uniform_pool_mut();
            let plan = BlurPlan::new(
                blur_kernel([*sigma_x, *sigma_y], *correlation),
                *tile_mode,
                &step,
                device.limits().max_texture_dimension_2d,
            );
            return Some(apply_blur(
                &plan,
                source,
                targets,
                BlurEncoder {
                    pipeline: pipelines.filters(device).blur(),
                    uniform_pool,
                    device,
                    encoder,
                },
            ));
        }
        ImageFilterPass::Lut(lut) => {
            apply_lut(
                lut,
                source,
                &targets[0],
                pipelines.filters(device).lut(),
                LutGpuEnv {
                    luts: replay_resources.luts_mut(),
                    resources,
                    device,
                    queue,
                    encoder,
                },
            );
        }
        ImageFilterPass::ColorMatrix(matrix) => {
            apply_color_matrix(
                matrix,
                source,
                &targets[0],
                pipelines.filters(device).color_matrix(),
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
        }
        ImageFilterPass::Projective(_) | ImageFilterPass::Resample { .. } => {
            let plan = ResamplePlan::of(filter, &step)
                .expect("BUG: a pass that maps its input has a plan");
            apply_resample(
                &plan,
                source,
                &targets[0],
                pipelines.filters(device).resample(),
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
        }
        ImageFilterPass::Program(pass) => {
            if !apply_program_filter(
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
            ) {
                return None;
            }
        }
    }
    Some(Texels::of(output))
}
