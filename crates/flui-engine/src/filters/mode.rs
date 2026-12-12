//! Per-pixel ColorFilter::Mode blend pass: composites a solid filter color
//! (SRC) over each layer pixel (DST) using one of the 28 Porter-Duff / W3C
//! blend modes.
//!
//! The only entry point is `apply_mode`, called by `fold_layer_filter_chain`
//! in `layers/offscreen.rs` when a
//! [`crate::record::command_ir::LayerFilter::Mode`] is present on a pending layer.
//!
//! ## Correctness contract
//!
//! - The source texture is premultiplied RGBA (DST).
//! - `filter_color` is the SRC in straight sRGB `[f32; 4]` (pre-converted by
//!   the caller via [`flui_painting::styling::Color::to_rgba_f32_array`]).
//! - The GPU shader unpremultiplies the DST pixel, computes
//!   `blend(src=filter_color, dst=straight_pixel, mode)` in straight sRGB space,
//!   and emits a premultiplied result via `BlendState::REPLACE`.
//! - The CPU oracle is [`flui_painting::styling::Color::blend`] with `self = filter_color`
//!   (SRC) and `dst = pixel_color` — the same function used in the GPU readback
//!   tests.
//!
//! ## Source and target
//!
//! The source is bound as a texture and the target is the render attachment:
//! two transients of the frame graph whose intervals overlap, so they never
//! alias (ADR-0429).

use std::sync::Arc;

use bytemuck::cast_slice;
use flui_painting::paint::BlendMode;

pub(crate) use pipeline::ModePipeline;
pub(crate) use pipeline::blend_mode_to_u32;

use generated::mode;

use crate::{graph::PassTarget, resources::uniform_pool::UniformPool};

mod generated;
mod pipeline;

/// Apply a Porter-Duff / W3C blend of `filter_color` (SRC) over each pixel of
/// `source` (DST), writing the filtered premultiplied RGBA into `target` with
/// the attachment operations the frame graph scheduled for it.
///
/// - `filter_color` — the filter color in straight sRGB `[r, g, b, a]` where
///   each channel is in `[0, 1]`.  This is the SRC of the blend.
/// - `blend_mode` — which Porter-Duff or W3C blend to apply.
/// - `source`: premultiplied RGBA of the layer's content or of the filter
///   before this one, the size of `target`.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU pass functions require device/encoder/pipeline/uniform pool plus the operation inputs"
)]
pub(crate) fn apply_mode(
    filter_color: [f32; 4],
    blend_mode: BlendMode,
    source: &wgpu::TextureView,
    target: &PassTarget,
    pipeline: &ModePipeline,
    uniform_pool: &mut UniformPool,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) {
    // Build the uniform: filter color + blend mode index.  The generated
    // `ModeUniforms::new` zero-fills the WGSL alignment padding.
    let uniform = mode::ModeUniforms::new(filter_color, blend_mode_to_u32(blend_mode));
    let uniform_slice = uniform_pool.alloc(cast_slice(&[uniform]));

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Mode Filter Bind Group"),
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

    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Mode Filter Pass"),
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
    // The vertex shader synthesises its 6 vertices: no vertex buffer.
    render_pass.draw(0..6, 0..1);
}
