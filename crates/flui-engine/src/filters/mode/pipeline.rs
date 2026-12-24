//! Pipeline and uniform layout for the per-pixel ColorFilter::Mode blend pass.
//!
//! [`ModePipeline`] owns the `wgpu::RenderPipeline` used by
//! [`super::apply_mode`].  It is format-parametric so the same pipeline
//! serves both windowed surface format and pooled offscreen target format.
//!
//! ## Uniform layout
//!
//! The generated `ModeUniforms` (see `super::generated`, derived from
//! `mode.wgsl` by `wgsl_bindgen`) packs the filter color and blend-mode index
//! into a 32-byte WGSL-compatible block:
//!
//! | Byte offset | Size | Rust field    | WGSL member    |
//! |-------------|------|---------------|----------------|
//! | 0           | 16   | `color`       | `vec4<f32>`    |
//! | 16          | 4    | `blend_mode`  | `u32`          |
//! | 20          | 12   | `_pad`        | `u32` × 3      |
//!
//! Total = 32 bytes (multiple of 16 ✓).
//!
//! ## Blend mode encoding
//!
//! `blend_mode` is `crate::shaders::blend_mode_number` of the filter's mode,
//! the numbering every blend shader shares through `blend_math.wgsl`.

use super::generated::mode;
use crate::device::{pipeline_device::PipelineDevice, pipeline_table::GroupLayout};

// ── Byte-identity gate ────────────────────────────────────────────────────────
//
// These const assertions are the layout gate.  If wgsl_bindgen generates a
// struct whose layout differs from the former hand-written `ModeUniform`, this
// file fails to compile — the layout drift must be fixed, not suppressed.
//
// Generated `ModeUniforms` must match `ModeUniforms` in `mode.wgsl` and the
// former hand-written struct byte-for-byte:
//
// | Byte offset | Size | Field        | WGSL member |
// |-------------|------|--------------|-------------|
// | 0           | 16   | `color`      | `vec4<f32>` |
// | 16          | 4    | `blend_mode` | `u32`       |
// | 20          | 12   | `_pad*`      | `u32` × 3   |
//
// Total = 32 bytes (multiple of 16 ✓).

/// The generated `ModeUniforms` must be exactly 32 bytes.
const _GENERATED_MODE_UNIFORMS_SIZE_CHECK: () = {
    assert!(std::mem::size_of::<mode::ModeUniforms>() == 32);
};

/// `color` must be at byte offset 0.
const _GENERATED_MODE_COLOR_OFFSET_CHECK: () = {
    assert!(std::mem::offset_of!(mode::ModeUniforms, color) == 0);
};

/// `blend_mode` must be at byte offset 16.
const _GENERATED_MODE_BLEND_MODE_OFFSET_CHECK: () = {
    assert!(std::mem::offset_of!(mode::ModeUniforms, blend_mode) == 16);
};

// ── Pipeline ──────────────────────────────────────────────────────────────────

/// Bind-group layout and render pipeline for the ColorFilter::Mode blend pass.
///
/// ## Bind-group layout (group 0)
///
/// | Binding | Stage | Type                  | Content                      |
/// |---------|-------|-----------------------|------------------------------|
/// | 0       | FS    | Uniform buffer        | `ModeUniforms` (generated)   |
/// | 1       | FS    | 2D float texture      | Source layer (premultiplied) |
/// | 2       | FS    | Non-filtering sampler | Nearest + ClampToEdge        |
///
/// The `Stage` column is the actual shader usage.  The generated
/// `WgpuBindGroup0` layout marks every binding `VERTEX_FRAGMENT` (wgsl_bindgen
/// does not derive per-stage visibility); this is wider than the former
/// hand-written FRAGMENT-only descriptor but permissive — wgpu accepts it and
/// the GPU readback suite confirms bit-identical output.
///
/// ## Blend state
///
/// `REPLACE` (no fixed-function blending): the fragment shader emits the full
/// premultiplied blended texel directly.
#[derive(Clone)]
pub(crate) struct ModePipeline {
    /// The single render pipeline (format-parametric at construction time).
    pub(crate) pipeline: wgpu::RenderPipeline,
    /// Cached bind-group layout for group 0 (uniform + source texture + sampler).
    pub(crate) bind_group_layout: GroupLayout,
    /// Shared nearest `ClampToEdge` sampler reused across draws.
    pub(crate) sampler: wgpu::Sampler,
}

impl ModePipeline {
    /// Build the pipeline for `surface_format`.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        samplers: &crate::filters::pass::FilterSamplers,
    ) -> Self {
        let bind_group_layout = gpu.bind_group_layout(
            "mode layout",
            mode::WgpuBindGroup0::LAYOUT_DESCRIPTOR.entries,
        );
        let pipeline = crate::filters::pass::create_fullscreen_replace_pipeline(
            gpu,
            crate::filters::pass::FullscreenPipelineSpec {
                label: "Mode Pipeline",
                bind_group_layouts: &[Some(&bind_group_layout)],
                shader: crate::shaders::MODE,
                surface_format,
                constants: &[],
            },
        );
        Self {
            pipeline,
            bind_group_layout,
            sampler: samplers.nearest.clone(),
        }
    }
}
