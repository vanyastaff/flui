//! Pipeline for the advanced-blend composite pass.
//!
//! [`AdvancedBlendPipeline`] owns the single `wgpu::RenderPipeline` used by
//! [`super::flush_advanced_layer`].  It is format-parametric so the same pipeline
//! serves both the windowed surface format and any offscreen target format.
//!
//! The shader computes the full composite before applying geometric clip coverage.

use super::generated::advanced_blend;
use crate::device::{pipeline_device::PipelineDevice, pipeline_table::GroupLayout};

// ── Layout gate ───────────────────────────────────────────────────────────────

// The uniform bytes go to the GPU as the Rust struct lays them out, so the
// generated `BlendUniforms` must place every field where `advanced_blend.wgsl`
// reads it: a generator or a type map that moves one fails these assertions.
//
// WGSL §13.4.1 alignment:
// `vec4`→16, `vec2`→8, `f32`/`u32`→4, `vec3`→16 (rounded up); struct size is a
// multiple of 16.
//
// | Byte offset | Size | Field           | WGSL member            |
// |-------------|------|-----------------|------------------------|
// | 0           | 16   | `op_bounds`     | `vec4<f32>`            |
// | 16          | 8    | `viewport_size` | `vec2<f32>`            |
// | 24          | 8    | `copy_origin`   | `vec2<f32>`            |
// | 32          | 8    | `copy_extent`   | `vec2<f32>`            |
// | 40          | 4    | `opacity`       | `f32`                  |
// | 44          | 4    | `_pad0`         | `f32` (align gap)      |
// | 48          | 12   | `tint_rgb`      | `vec3<f32>` (align 16) |
// | 60          | 4    | `mode`          | `u32`                  |
// | 64          | 8    | `src_uv_min`    | `vec2<f32>`            |
// | 72          | 8    | `src_uv_max`    | `vec2<f32>`            |
//
// Total = 80 bytes (multiple of 16).

/// The generated `BlendUniforms` must be exactly 80 bytes.
const _GENERATED_BLEND_UNIFORMS_SIZE_CHECK: () = {
    assert!(std::mem::size_of::<advanced_blend::BlendUniforms>() == 80);
};

/// Field offsets must match the WGSL uniform-block layout exactly.  The
/// `tint_rgb` (offset 48) / `mode` (offset 60) pair is the tight `vec3`+`u32`
/// pack that a wrong type map (e.g. `Vec3A`) would break.
const _GENERATED_BLEND_FIELD_OFFSET_CHECKS: () = {
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, op_bounds) == 0);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, viewport_size) == 16);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, copy_origin) == 24);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, copy_extent) == 32);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, opacity) == 40);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, tint_rgb) == 48);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, mode) == 60);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, src_uv_min) == 64);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, src_uv_max) == 72);
};

// ── Pipeline ──────────────────────────────────────────────────────────────────

/// Bind-group layout and render pipeline for the advanced-blend composite pass.
///
/// ## Bind-group layout (group 0)
///
/// | Binding | Stage    | Type                    | Content                      |
/// |---------|----------|-------------------------|------------------------------|
/// | 0       | VS + FS  | Uniform buffer          | `BlendUniforms` (generated)  |
/// | 1       | FS       | 2D float texture        | Foreground (premultiplied)   |
/// | 2       | FS       | 2D float texture        | Backdrop copy (premultiplied)|
/// | 3       | FS       | Non-filtering sampler   | Nearest + ClampToEdge        |
///
/// The `Stage` column is where the shader reads the binding. The generated
/// layout marks every binding `VERTEX_FRAGMENT`, because `wgsl_bindgen` derives
/// no per-stage visibility; wgpu accepts a layout wider than its use.
///
/// ## Blend state
///
/// `REPLACE` (no fixed-function blending): the fragment shader emits the full
/// premultiplied composite directly; the GPU hardware must not re-blend it.
#[derive(Clone)]
pub(crate) struct AdvancedBlendPipeline {
    /// The single render pipeline (format-parametric at construction time).
    pub(crate) pipeline: wgpu::RenderPipeline,
    /// Cached group-0 bind-group layout reused across blend passes.
    pub(crate) bind_group_layout: GroupLayout,
    /// Shared nearest `ClampToEdge` sampler for pixel-aligned foregrounds.
    pub(crate) nearest_sampler: wgpu::Sampler,
    /// Shared linear `ClampToEdge` sampler for filtered foregrounds.
    pub(crate) linear_sampler: wgpu::Sampler,
}

impl AdvancedBlendPipeline {
    /// Build the pipeline for `surface_format`.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        mask_layout: &GroupLayout,
        samplers: &crate::filters::pass::FilterSamplers,
    ) -> Self {
        let bind_group_layout = gpu.bind_group_layout(
            "advanced_blend layout",
            advanced_blend::WgpuBindGroup0::LAYOUT_DESCRIPTOR.entries,
        );
        let clamp_plus = crate::shaders::clamp_plus_constant(surface_format);
        let pipeline = crate::filters::pass::create_fullscreen_replace_pipeline(
            gpu,
            crate::filters::pass::FullscreenPipelineSpec {
                label: "Advanced Blend Pipeline",
                bind_group_layouts: &[Some(&bind_group_layout), Some(mask_layout)],
                shader: crate::shaders::ADVANCED_BLEND,
                surface_format,
                constants: &clamp_plus,
            },
        );

        Self {
            pipeline,
            bind_group_layout,
            nearest_sampler: samplers.nearest.clone(),
            linear_sampler: samplers.linear.clone(),
        }
    }
}
