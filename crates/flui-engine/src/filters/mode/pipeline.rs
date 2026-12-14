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
//! `blend_mode_to_u32` maps each [`flui_painting::paint::BlendMode`] variant to
//! a `u32` by **declaration order** (0-indexed), so the WGSL switch statement
//! in `mode.wgsl` can use a dense integer dispatch.  The mapping is an
//! exhaustive match — no `_` fallthrough — so adding a new variant is a
//! compile error until the WGSL is updated.
//!
//! The "must match" comment in `mode.wgsl` keeps both sides auditable at a glance.

use flui_painting::paint::BlendMode;

use super::generated::mode;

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

/// Map a [`BlendMode`] to its `u.blend_mode` integer in `mode.wgsl`.
///
/// The encoding is declaration order for `Clear..Modulate` (0..13), then **id 14
/// is INTENTIONALLY UNUSED** (a deliberate gap so the separable-advanced range
/// starts at 15), then `Screen..Luminosity` (15..29). It is NOT pure declaration
/// order from `Screen` onward. The WGSL id chain in `mode.wgsl` uses the same
/// constants — keep them in sync (GPU readback pins one mode per dispatch branch;
/// full 29-mode pinning is a documented follow-up).
///
/// This is an exhaustive match (no `_` fallthrough): adding a new `BlendMode`
/// variant without updating the WGSL is a compile error.
pub(crate) fn blend_mode_to_u32(mode: BlendMode) -> u32 {
    // Must match the id chain in mode.wgsl (id 14 intentionally unused).
    match mode {
        BlendMode::Clear => 0,
        BlendMode::Src => 1,
        BlendMode::Dst => 2,
        BlendMode::SrcOver => 3,
        BlendMode::DstOver => 4,
        BlendMode::SrcIn => 5,
        BlendMode::DstIn => 6,
        BlendMode::SrcOut => 7,
        BlendMode::DstOut => 8,
        BlendMode::SrcAtop => 9,
        BlendMode::DstAtop => 10,
        BlendMode::Xor => 11,
        BlendMode::Plus => 12,
        BlendMode::Modulate => 13,
        BlendMode::Screen => 15,
        BlendMode::Overlay => 16,
        BlendMode::Darken => 17,
        BlendMode::Lighten => 18,
        BlendMode::ColorDodge => 19,
        BlendMode::ColorBurn => 20,
        BlendMode::HardLight => 21,
        BlendMode::SoftLight => 22,
        BlendMode::Difference => 23,
        BlendMode::Exclusion => 24,
        BlendMode::Multiply => 25,
        BlendMode::Hue => 26,
        BlendMode::Saturation => 27,
        BlendMode::Color => 28,
        BlendMode::Luminosity => 29,
    }
}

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
    pub(crate) bind_group_layout: wgpu::BindGroupLayout,
    /// Shared nearest `ClampToEdge` sampler reused across draws.
    pub(crate) sampler: wgpu::Sampler,
}

impl ModePipeline {
    /// Build the pipeline for `surface_format`.
    pub(crate) fn new(
        gpu: crate::pipelines::PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        samplers: &crate::filters::pass::FilterSamplers,
    ) -> Self {
        let bind_group_layout = mode::WgpuBindGroup0::get_bind_group_layout(gpu.device());
        let pipeline = crate::filters::pass::create_fullscreen_replace_pipeline(
            gpu,
            crate::filters::pass::FullscreenPipelineSpec {
                label: "Mode Pipeline",
                bind_group_layouts: &[Some(&bind_group_layout)],
                wgsl: crate::shaders::MODE,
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
