//! Per-pixel color-matrix filter pass: applies a 5×4 color matrix to a
//! premultiplied offscreen, writing the filtered result into a target its
//! caller binds.
//!
//! ## Correctness contract
//!
//! - The source texture is premultiplied RGBA.
//! - The matrix operates on straight (un-premultiplied) RGBA — the WGSL shader
//!   unpremultiplies, applies the matrix, clamps to `[0, 1]` per channel, and
//!   re-premultiplies before writing.  This is bit-identical to
//!   [`flui_painting::paint::ColorMatrix::apply`] on the straight color.
//! - The output texture is rendered with `LoadOp::Clear(TRANSPARENT)` so
//!   pixels outside the viewport are transparent.
//! - `BlendState::REPLACE` is used; the GPU must not re-blend the result.
//!
//! ## Targets
//!
//! The source is bound as a texture and the target is the render attachment
//! the frame graph bound to the pass: an image filter's pass or a step of a
//! layer's filter chain (ADR-0429). The two are distinct textures.

use bytemuck::cast_slice;

pub(crate) use pipeline::ColorMatrixPipeline;
use pipeline::color_matrix_uniform_from_values;

use crate::{
    filters::pass::{SingleSourceFilterPass, encode_single_source_filter},
    graph::PassTarget,
    resources::uniform_pool::UniformPool,
};

mod generated;
mod pipeline;

/// Apply a 5×4 color matrix to `source`, writing filtered premultiplied RGBA
/// into `target`.
///
/// `matrix_values` is the flat row-major `[f32; 20]` color matrix:
/// `[r0..r3, off_r,  g0..g3, off_g,  b0..b3, off_b,  a0..a3, off_a]`.
pub(crate) fn apply_color_matrix(
    matrix_values: [f32; 20],
    source: &wgpu::TextureView,
    target: &PassTarget,
    pipeline: &ColorMatrixPipeline,
    uniform_pool: &mut UniformPool,
    device: &wgpu::Device,
    encoder: &mut crate::device::encoder::FrameEncoder,
) {
    let uniform = color_matrix_uniform_from_values(matrix_values);
    encode_single_source_filter(
        SingleSourceFilterPass {
            label: "Color Matrix Filter Pass",
            pipeline: &pipeline.pipeline,
            bind_group_layout: &pipeline.bind_group_layout,
            sampler: &pipeline.sampler,
            uniform_bytes: cast_slice(&[uniform]),
            source,
            target,
            timestamp_writes: None,
        },
        uniform_pool,
        device,
        encoder,
    );
}
