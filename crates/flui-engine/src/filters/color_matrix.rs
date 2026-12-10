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
//! the caller binds: the frame graph for an image filter's pass (ADR-0429),
//! the layer pool for a layer's filter chain. The two are distinct textures.

use std::sync::Arc;

use bytemuck::cast_slice;

pub(crate) use pipeline::ColorMatrixPipeline;
use pipeline::color_matrix_uniform_from_values;

use crate::{graph::PassTarget, resources::uniform_pool::UniformPool};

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
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) {
    // The uniform is written into a frame-distinct slice of the uniform pool:
    // each filtered layer binds its own matrix.
    let uniform = color_matrix_uniform_from_values(matrix_values);
    let uniform_slice = uniform_pool.alloc(cast_slice(&[uniform]));

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Color Matrix Bind Group"),
        layout: &pipeline.bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_slice.as_binding_resource(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(source),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
            },
        ],
    });

    // A first write clears to TRANSPARENT, so pixels outside the source
    // content are transparent (R3).
    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Color Matrix Filter Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &target.view,
            resolve_target: None,
            depth_slice: None,
            ops: target.ops,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    render_pass.set_pipeline(&pipeline.pipeline);
    render_pass.set_bind_group(0, &bind_group, &[]);
    // 6 vertices synthesised in the VS, no vertex buffer.
    render_pass.draw(0..6, 0..1);
}
