//! Resample: a texture seen through an affine or projective map, read
//! nearest, bilinearly, as the mean of what a pixel covers, or through a
//! separable 16-tap Mitchell-Netravali bicubic filter, into a target its
//! caller binds.
//!
//! [`draw`] is the pass a transform image filter and a transform
//! layer with a perspective row lower to (ADR-0437). Each output texel shows
//! the source at the map of its centre, or of a grid of points about it for a
//! mean, divided by its homogeneous coordinate, so rotation, shear, scale and
//! perspective need no special case and the perspective is exact per sample.
//! Past the source's edge the sampler clamps, past a decal rect the caller gives it, and at or
//! behind the camera plane (nearer than `crate::record::homography::W_MIN`), it reads transparent
//! black.

use bytemuck::cast_slice;

pub(crate) use crate::record::resample::{Homography, ResampleFilter, ResamplePlan};
pub(crate) use pipeline::ResamplePipeline;

use crate::{
    filters::sheet::{Between, StepDraw},
    resources::uniform_pool::UniformPool,
};

mod generated;
mod pipeline;

use generated::resample;

/// What the shader reads for `plan`: the output texel whose centre is `p` shows the source at
/// `(X, Y) / Z`, where `(X, Y, Z) = map · (p, 1)`, read through the plan's filter (a mean maps a grid of
/// points about `p`). A point outside the decal, or whose `Z` is not positive or exceeds `1 / W_MIN` (a
/// point at or behind the camera plane, [`Homography`]), reads transparent black. An affine map has
/// `Z = 1` everywhere.
fn uniforms(plan: &ResamplePlan) -> resample::ResampleUniforms {
    let (x_axis, y_axis, origin) = (plan.map.x_axis, plan.map.y_axis, plan.map.z_axis);
    let (mode, cubic_bc) = match plan.filter {
        ResampleFilter::Linear => (0_u32, [0.0, 0.0]),
        ResampleFilter::Cubic(cubic) => (1_u32, [cubic.b(), cubic.c()]),
        ResampleFilter::Mean => (2_u32, [0.0, 0.0]),
        ResampleFilter::Nearest => (3_u32, [0.0, 0.0]),
    };
    // `resample.wgsl` tests `all(source >= decal.xy) && all(source <= decal.zw)`
    // inclusively; emit inverted bounds for an empty decal so even `(0, 0)`
    // decals to transparent black.
    let decal = if plan.decal.is_empty() {
        [1.0_f32, 1.0, -1.0, -1.0]
    } else {
        [
            plan.decal.left() as f32,
            plan.decal.top() as f32,
            plan.decal.right() as f32,
            plan.decal.bottom() as f32,
        ]
    };
    resample::ResampleUniforms::new(
        [
            x_axis.x as f32,
            y_axis.x as f32,
            x_axis.y as f32,
            y_axis.y as f32,
        ],
        [origin.x as f32, origin.y as f32],
        [plan.source_size.0 as f32, plan.source_size.1 as f32],
        decal,
        cubic_bc,
        mode,
        0,
        [
            x_axis.z as f32,
            y_axis.z as f32,
            origin.z as f32,
            crate::record::homography::W_MIN as f32,
        ],
    )
}

/// The pass of `plan`, where its textures are shared `between` tiles.
pub(crate) fn draw<'a>(
    plan: &ResamplePlan,
    between: Option<Between>,
    pipeline: &'a ResamplePipeline,
    uniform_pool: &mut UniformPool,
) -> StepDraw<'a> {
    let plan = between.map_or(*plan, |at| {
        plan.between(at.source_at, at.source_size, at.target_at)
    });
    StepDraw {
        label: "FLUI Resample Pass",
        pipeline: &pipeline.pipeline,
        layout: &pipeline.bind_group_layout,
        uniforms: uniform_pool.alloc(cast_slice(&[uniforms(&plan)])),
        sampler: Some(&pipeline.sampler),
        lookup: None,
    }
}
