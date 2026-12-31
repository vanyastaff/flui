//! One step of a device filter chain encoded into the targets the frame
//! graph bound to it: the one encoding a layer filter's chain and a backdrop's
//! chain share (ADR-0468 §2).

use flui_foundation::geometry::Rect;

use crate::{
    filters::program::apply_program_filter,
    graph::PassTarget,
    record::{
        blur_plan::Texels,
        command_ir::{ChainStep, ImageFilterPass},
        step_plan::StepPlan,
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
/// program pass failed closed (ADR-0467 §3).
pub(crate) fn apply(pass: Pass<'_>, gpu: Gpu<'_>) -> Option<Texels> {
    let Pass {
        filter,
        step,
        source,
        content_bounds,
        targets,
    } = pass;
    let Gpu {
        mut ctx,
        viewport_bind_group,
    } = gpu;
    if let ImageFilterPass::Program(program) = filter {
        let ReplayContext {
            pipelines,
            resources,
            device,
            encoder,
            ..
        } = ctx;
        let is_drawn = apply_program_filter(
            program,
            source,
            step.support,
            content_bounds,
            step.input,
            step.output,
            &targets[0],
            pipelines.fragment_programs_on(device),
            resources,
            device,
            encoder,
            viewport_bind_group,
        );
        return is_drawn.then(|| Texels::of(step.output));
    }
    let limit = ctx.device.limits().max_texture_dimension_2d;
    let plan =
        StepPlan::of(filter, &step, limit).expect("BUG: only a fragment program has no plan");
    ctx.filter_steps().1.apply(&plan, source, targets);
    Some(plan.makes)
}
