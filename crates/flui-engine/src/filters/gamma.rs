//! Per-pixel sRGB ↔ linear-light gamma transfer filter pass.
//!
//! Applies the IEC 61966-2-1 piecewise transfer function to each RGB channel of a
//! premultiplied layer offscreen.  Alpha is always passed through unchanged.
//!
//! The only entry point is `apply_gamma`, called by `fold_layer_filter_chain`
//! in `layers/offscreen.rs` when a
//! [`crate::record::command_ir::LayerFilter::Gamma`] is present on a pending layer.
//!
//! ## Correctness contract
//!
//! - The source texture is premultiplied RGBA.
//! - The transfer function operates on **straight** (un-premultiplied) RGB — the
//!   WGSL shader unpremultiplies, applies the per-channel transfer, clamps to
//!   `[0, 1]`, and re-premultiplies before writing.
//! - Alpha is left unchanged (it is not part of the gamma transfer).
//! - The CPU oracle is [`flui_painting::styling::srgb_to_linear`] /
//!   [`flui_painting::styling::linear_to_srgb`] — the same functions used in
//!   the GPU readback tests.
//!
//! ## Source and target
//!
//! The source is bound as a texture and the target is the render attachment:
//! two transients of the frame graph whose intervals overlap, so they never
//! alias (ADR-0429).

use bytemuck::cast_slice;

pub(crate) use pipeline::GammaPipeline;
use pipeline::gamma_direction_to_u32;

use crate::{
    filters::pass::{SingleSourceFilterPass, encode_single_source_filter},
    graph::PassTarget,
    record::command_ir::GammaDirection,
    resources::uniform_pool::UniformPool,
};

mod generated;
mod pipeline;

use generated::gamma;

/// Apply the sRGB ↔ linear-light gamma transfer to `source`, writing the
/// filtered premultiplied RGBA into `target` with the attachment operations
/// the frame graph scheduled for it.
///
/// - `direction` — which transfer direction to apply (sRGB→linear or linear→sRGB).
/// - `source`: premultiplied RGBA of the layer's content or of the filter
///   before this one, the size of `target`.
pub(crate) fn apply_gamma(
    direction: GammaDirection,
    source: &wgpu::TextureView,
    target: &PassTarget,
    pipeline: &GammaPipeline,
    uniform_pool: &mut UniformPool,
    device: &wgpu::Device,
    encoder: &mut crate::device::encoder::FrameEncoder,
) {
    let uniform = gamma::GammaUniforms::new(gamma_direction_to_u32(direction));
    encode_single_source_filter(
        SingleSourceFilterPass {
            label: "Gamma Filter Pass",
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
