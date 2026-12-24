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
        command_ir::{ChainStep, ImageFilterPass},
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
    match filter {
        ImageFilterPass::Identity => {}
        ImageFilterPass::Morph { radius, op } => {
            apply_morphology(
                *radius,
                *op,
                source,
                support,
                input.origin,
                input.dim,
                pipelines.filters(device).morphology(),
                [&targets[0], &targets[1]],
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
        }
        ImageFilterPass::Blur {
            sigma_x,
            sigma_y,
            tile_mode,
        } => {
            let (uniform_pool, profiler) = resources.pools_mut();
            let plan = BlurPlan::new(
                [*sigma_x, *sigma_y],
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
                    profiler,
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
                *matrix,
                source,
                &targets[0],
                pipelines.filters(device).color_matrix(),
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
        }
        ImageFilterPass::Projective(pass) => {
            apply_resample(
                pass.map.texel_map(origins.0, origins.1),
                pass.filter,
                source,
                input.dim,
                decal(pass.filter.reach()),
                &targets[0],
                pipelines.filters(device).resample(),
                resources.uniform_pool_mut(),
                device,
                encoder,
            );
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
