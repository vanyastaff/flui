// Per-pixel ColorFilter::Mode uses shared color_filter arithmetic.
// Input is a premultiplied layer texel; the filter color is straight sRGB.
// The blend mode is `shaders::blend_mode_number` of the filter's mode.

// ─── Uniforms ─────────────────────────────────────────────────────────────────

// WGSL uniform-block layout:
//   vec4<f32>  color      → 16 bytes (align 16)
//   u32        blend_mode →  4 bytes
//   u32        _pad[3]    → 12 bytes padding
// Total: 32 bytes (multiple of 16 ✓).
//
// Rust side: the generated `ModeUniforms { color: [f32;4], blend_mode: u32,
// _pad0/_pad1/_pad2: u32 }` (wgsl_bindgen, see mode/generated.rs) = 32 bytes.
import package::color_filter::filter_mode;

struct ModeUniforms {
    /// Filter color in straight sRGB [r, g, b, a] (SRC for the blend).
    color: vec4<f32>,
    /// Blend mode number, `shaders::blend_mode_number` of the filter's mode.
    blend_mode: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0)
var<uniform> u: ModeUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

@group(0) @binding(2)
var src_sampler: sampler;

// ─── Vertex stage ─────────────────────────────────────────────────────────────

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0)       uv:       vec2<f32>,
}

// Fullscreen oversized CCW triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    var out: VertexOutput;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return filter_mode(u.color, textureSample(src_texture, src_sampler, in.uv), u.blend_mode);
}
