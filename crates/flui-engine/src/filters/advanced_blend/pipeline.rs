//! Pipeline and mode-discriminant mapping for the advanced-blend composite pass.
//!
//! [`AdvancedBlendPipeline`] owns the single `wgpu::RenderPipeline` used by
//! [`super::flush_advanced_layer`].  It is format-parametric so the same pipeline
//! serves both the windowed surface format and any offscreen target format.
//!
//! [`mode_to_u32`] maps every [`BlendMode`] to the WGSL switch. The shader
//! computes the full composite before applying geometric clip coverage.

use flui_painting::paint::BlendMode;

use super::generated::advanced_blend;

// ── Byte-identity gate (generated `BlendUniforms` vs the WGSL block) ──────────

// These const assertions are the layout gate.  If wgsl_bindgen generates a
// struct whose layout differs from the former hand-written `BlendUniformData`,
// this file fails to compile — the layout drift must be fixed, not suppressed.
//
// Generated `BlendUniforms` must match `BlendUniforms` in `advanced_blend.wgsl`
// and the former hand-written struct byte-for-byte.  WGSL §13.4.1 alignment:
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
// | 80          | 16   | `clip_rect`     | `vec4<f32>`            |
// | 96          | 16   | `clip_inv`      | `vec4<f32>`            |
// | 112         | 8    | `clip_origin`   | `vec2<f32>`            |
// | 120         | 8    | `_pad1`         | `vec2<f32>` (size gap) |
//
// Total = 128 bytes (multiple of 16).

/// The generated `BlendUniforms` must be exactly 128 bytes.
const _GENERATED_BLEND_UNIFORMS_SIZE_CHECK: () = {
    assert!(std::mem::size_of::<advanced_blend::BlendUniforms>() == 128);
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
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, clip_rect) == 80);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, clip_inv) == 96);
    assert!(std::mem::offset_of!(advanced_blend::BlendUniforms, clip_origin) == 112);
};

// ── Mode discriminant mapping ─────────────────────────────────────────────────

/// Map every blend mode to its composite shader discriminant.
///
/// The discriminant assignment (0–14) is an engine-internal contract shared
/// only between this function and `advanced_blend.wgsl`.  It is NOT derived
/// from `BlendMode`'s Rust enum discriminant.
pub(crate) fn mode_to_u32(mode: BlendMode) -> u32 {
    match mode {
        // ── Separable modes (0–10) ────────────────────────────────────────
        BlendMode::Multiply => 0,
        BlendMode::Screen => 1,
        BlendMode::Overlay => 2,
        BlendMode::Darken => 3,
        BlendMode::Lighten => 4,
        BlendMode::ColorDodge => 5,
        BlendMode::ColorBurn => 6,
        BlendMode::HardLight => 7,
        BlendMode::SoftLight => 8,
        BlendMode::Difference => 9,
        BlendMode::Exclusion => 10,
        // ── Non-separable modes (11–14) ───────────────────────────────────
        BlendMode::Hue => 11,
        BlendMode::Saturation => 12,
        BlendMode::Color => 13,
        BlendMode::Luminosity => 14,
        // Porter-Duff and Modulate share the masked destination-reading path.
        //
        // Listed exhaustively so adding a new BlendMode variant is a *compile error*,
        // not a silent runtime panic.  A wildcard arm would compile fine and only
        // panic at runtime — that defeats the static-exhaustiveness guarantee.
        BlendMode::Clear => 15,
        BlendMode::Src => 16,
        BlendMode::Dst => 17,
        BlendMode::SrcOver => 18,
        BlendMode::DstOver => 19,
        BlendMode::SrcIn => 20,
        BlendMode::DstIn => 21,
        BlendMode::SrcOut => 22,
        BlendMode::DstOut => 23,
        BlendMode::SrcAtop => 24,
        BlendMode::DstAtop => 25,
        BlendMode::Xor => 26,
        BlendMode::Plus => 27,
        BlendMode::Modulate => 28,
    }
}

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
/// The `Stage` column is the actual shader usage.  The generated
/// `WgpuBindGroup0` layout marks every binding `VERTEX_FRAGMENT` (wgsl_bindgen
/// does not derive per-stage visibility); this is wider than the former
/// hand-written descriptor (bindings 1–3 were FRAGMENT-only) but permissive —
/// wgpu accepts it and the GPU readback suite confirms bit-identical output.
///
/// ## Blend state
///
/// `REPLACE` (no fixed-function blending): the fragment shader emits the full
/// premultiplied composite directly; the GPU hardware must not re-blend it.
pub(crate) struct AdvancedBlendPipeline {
    /// The single render pipeline (format-parametric at construction time).
    pub(crate) pipeline: wgpu::RenderPipeline,
    /// Cached group-0 bind-group layout reused across blend passes.
    pub(crate) bind_group_layout: wgpu::BindGroupLayout,
    /// Cached nearest ClampToEdge sampler for pixel-aligned foregrounds.
    pub(crate) nearest_sampler: wgpu::Sampler,
    /// Cached linear ClampToEdge sampler for filtered foregrounds.
    pub(crate) linear_sampler: wgpu::Sampler,
}

impl AdvancedBlendPipeline {
    /// Build the pipeline for `surface_format`.
    ///
    /// Compilation of the WGSL shader module happens here; a wgpu validation
    /// error surfaces at this call site, which the synthetic-op GPU test
    /// exercises before any production caller exists.
    pub(crate) fn new(
        gpu: crate::pipelines::PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        mask_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let device = gpu.device();
        // The bind-group layout is sourced from the generated bindings, which
        // derive it directly from the WGSL source — no hand-maintained descriptor.
        let bind_group_layout = advanced_blend::WgpuBindGroup0::get_bind_group_layout(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Advanced Blend Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout), Some(mask_layout)],
            immediate_size: 0,
        });

        // `build.rs` resolved the shader's `blend_math` import with WESL, so
        // this is plain WGSL; a broken import fails the build, not this call.
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Advanced Blend Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                crate::shaders::ADVANCED_BLEND,
            )),
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Advanced Blend Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                // No vertex buffers: the VS synthesises 6 vertices from
                // `@builtin(vertex_index)`, forming a quad over `op_bounds`.
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    // REPLACE: the shader emits the full premultiplied composite.
                    // Fixed-function blending must not re-blend the result.
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[(
                        "clamp_plus",
                        if surface_format == wgpu::TextureFormat::Rgba16Float {
                            0.0
                        } else {
                            1.0
                        },
                    )],
                    ..Default::default()
                },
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

        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Advanced Blend Nearest Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Advanced Blend Linear Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Self {
            pipeline,
            bind_group_layout,
            nearest_sampler,
            linear_sampler,
        }
    }
}
