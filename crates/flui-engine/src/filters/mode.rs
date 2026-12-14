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

use bytemuck::cast_slice;
use flui_painting::paint::BlendMode;

pub(crate) use pipeline::ModePipeline;
pub(crate) use pipeline::blend_mode_to_u32;

use generated::mode;

use crate::{
    filters::pass::{SingleSourceFilterPass, encode_single_source_filter},
    graph::PassTarget,
    resources::uniform_pool::UniformPool,
};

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
    device: &wgpu::Device,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) {
    let uniform = mode::ModeUniforms::new(filter_color, blend_mode_to_u32(blend_mode));
    encode_single_source_filter(
        SingleSourceFilterPass {
            label: "Mode Filter Pass",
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
