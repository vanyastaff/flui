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
    /// Cached Nearest + ClampToEdge sampler reused across draws.
    pub(crate) sampler: wgpu::Sampler,
}

impl ModePipeline {
    /// Build the pipeline for `surface_format`.
    ///
    /// WGSL shader compilation happens here; a wgpu validation error surfaces
    /// at this call site, which the GPU construction test exercises.
    pub(crate) fn new(
        gpu: crate::pipelines::PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let device = gpu.device();
        // The bind-group layout is sourced from the generated bindings, which
        // derive it directly from the WGSL source — no hand-maintained descriptor.
        let bind_group_layout = mode::WgpuBindGroup0::get_bind_group_layout(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Mode Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Mode Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(crate::shaders::MODE)),
        });

        let pipeline = gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Mode Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                // No vertex buffers: the VS synthesises 6 vertices from
                // `@builtin(vertex_index)`, forming a full-viewport quad.
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    // REPLACE: the shader emits the full premultiplied result.
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: gpu.cache(),
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Mode Nearest Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            bind_group_layout,
            sampler,
        }
    }
}
