//! Resample: a texture seen through an affine or projective map, read
//! nearest, bilinearly, as the mean of what a pixel covers, or through a
//! separable 16-tap Mitchell-Netravali bicubic filter, into a target its
//! caller binds.
//!
//! [`apply_resample`] is the pass a transform image filter and a transform
//! layer with a perspective row lower to (ADR-0437). Each output texel shows
//! the source at the map of its centre, or of a grid of points about it for a
//! mean, divided by its homogeneous coordinate, so rotation, shear, scale and
//! perspective need no special case and the perspective is exact per sample.
//! Past the source's edge the sampler clamps, past a decal rect the caller gives it, and at or
//! behind the camera plane (nearer than `crate::record::homography::W_MIN`), it reads transparent
//! black.

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;

pub(crate) use crate::record::resample::{Homography, ResampleFilter};
pub(crate) use pipeline::ResamplePipeline;

use crate::{
    filters::pass::{SingleSourceFilterPass, encode_single_source_filter},
    graph::PassTarget,
    resources::uniform_pool::UniformPool,
};

mod generated;
mod pipeline;

use generated::resample;

/// `source` (of `source_size` texels) resampled into `target`: the output
/// texel whose centre is `p` shows the source at `(X, Y) / Z`, where
/// `(X, Y, Z) = map · (p, 1)`, both in texels from each texture's top-left
/// corner, read through `filter` (a mean maps a grid of points about `p`). A point outside
/// `decal` (source texels), or
/// whose `Z` is not positive or exceeds `1 / W_MIN` (a point at or behind the
/// camera plane, [`Homography`]), reads transparent black. An affine map has
/// `Z = 1` everywhere.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU pass functions require device/encoder/pipeline/resources plus the operation inputs"
)]
pub(crate) fn apply_resample(
    map: glam::DMat3,
    filter: ResampleFilter,
    source: &wgpu::TextureView,
    source_size: (u32, u32),
    decal: Rect<f64>,
    target: &PassTarget,
    pipeline: &ResamplePipeline,
    uniform_pool: &mut UniformPool,
    device: &wgpu::Device,
    encoder: &mut crate::device::encoder::FrameEncoder,
) {
    let (x_axis, y_axis, origin) = (map.x_axis, map.y_axis, map.z_axis);
    let (mode, cubic_bc) = match filter {
        ResampleFilter::Nearest | ResampleFilter::Linear => (0_u32, [0.0, 0.0]),
        ResampleFilter::Cubic(cubic) => (1_u32, [cubic.b(), cubic.c()]),
        ResampleFilter::Mean => (2_u32, [0.0, 0.0]),
    };
    // `resample.wgsl` tests `all(source >= decal.xy) && all(source <= decal.zw)`
    // inclusively; emit inverted bounds for an empty decal so even `(0, 0)`
    // decals to transparent black.
    let decal_bounds = if decal.is_empty() {
        [1.0_f32, 1.0, -1.0, -1.0]
    } else {
        [
            decal.left() as f32,
            decal.top() as f32,
            decal.right() as f32,
            decal.bottom() as f32,
        ]
    };
    let uniform = resample::ResampleUniforms::new(
        [
            x_axis.x as f32,
            y_axis.x as f32,
            x_axis.y as f32,
            y_axis.y as f32,
        ],
        [origin.x as f32, origin.y as f32],
        [source_size.0 as f32, source_size.1 as f32],
        decal_bounds,
        cubic_bc,
        mode,
        0,
        [
            x_axis.z as f32,
            y_axis.z as f32,
            origin.z as f32,
            crate::record::homography::W_MIN as f32,
        ],
    );
    let sampler = match filter.filter_mode() {
        wgpu::FilterMode::Nearest => &pipeline.nearest_sampler,
        wgpu::FilterMode::Linear => &pipeline.linear_sampler,
    };
    encode_single_source_filter(
        SingleSourceFilterPass {
            label: "FLUI Resample Pass",
            pipeline: &pipeline.pipeline,
            bind_group_layout: &pipeline.bind_group_layout,
            sampler,
            uniform_bytes: cast_slice(&[uniform]),
            source,
            target,
        },
        uniform_pool,
        device,
        encoder,
    );
}
