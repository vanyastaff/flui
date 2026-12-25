// color_matrix.wgsl
//
// Per-pixel 5×4 color-matrix filter applied to a premultiplied layer offscreen.
//
// ## Correctness contract
//
// The layer texture is premultiplied RGBA.  The color-matrix spec (CSS Filter
// Effects §10.2, `ColorMatrix::apply` in flui-types) operates on **straight**
// (un-premultiplied) RGBA.  This shader therefore:
//
//   1. Samples the source texel `t` (premultiplied RGBA).
//   2. Un-premultiplies: straight = t.rgb / t.a  (guard: if t.a == 0 → vec3(0)).
//   3. Applies the 5×4 color matrix on straight RGBA:
//        out.r = dot(M_row0, vec4(r,g,b,a)) + offset.r
//        out.g = dot(M_row1, vec4(r,g,b,a)) + offset.g
//        out.b = dot(M_row2, vec4(r,g,b,a)) + offset.b
//        out.a = dot(M_row3, vec4(r,g,b,a)) + offset.a
//      (u.m is uploaded as the columns of M so that `u.m * straight` computes
//       the row dot-products via WGSL's column-major mat*vec.)
//   4. Clamps every output channel to [0, 1].
//   5. Re-premultiplies: out.rgb *= out.a
//   6. Emits with BlendState::REPLACE (no fixed-function blending).
//
// This sequence is bit-identical to `ColorMatrix::apply` on the straight color.
//
// ## Bind-group layout (group 0)
//
// | Binding | Stage | Type                  | Content                      |
// |---------|-------|-----------------------|------------------------------|
// | 0       | FS    | Uniform buffer        | `ColorMatrixUniforms`        |
// | 1       | FS    | 2D float texture      | Source layer (premultiplied) |
// | 2       | FS    | Non-filtering sampler | Nearest + ClampToEdge        |
//
// ## Vertex stage
//
// No vertex buffer. The VS synthesizes 3 vertices from `@builtin(vertex_index)`
// forming an oversized CCW triangle covering the full viewport.

// ─── Uniforms ────────────────────────────────────────────────────────────────

// WGSL uniform-block layout (§13.4.1 / WebGPU §3.13.3):
//   mat4x4<f32>  →  64 bytes (align 16)
//   vec4<f32>    →  16 bytes (align 16)
// Total: 80 bytes (multiple of 16 ✓).
//
// Rust side: the generated `ColorMatrixUniforms { m: [[f32; 4]; 4], offset: [f32; 4] }`.
// `m[i]` is COLUMN i of the weight matrix M (see `color_matrix_uniform_from_values`).
// Because WGSL `mat4x4<f32>` is column-major, the Rust `[[f32;4];4]` blocks are
// read as columns.  Packing column i of M into m[i] means WGSL's `u.m` equals M,
// and `u.m * straight` computes the correct row dot-products.
import package::color_filter::filter_matrix;

struct ColorMatrixUniforms {
    /// Columns 0..3 of the 4×4 weight matrix M.
    /// WGSL reads each [f32;4] block as a column, so u.m == M.
    m: mat4x4<f32>,
    /// Additive bias for each output channel (R/G/B/A).
    offset: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> u: ColorMatrixUniforms;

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
    let t = textureSample(src_texture, src_sampler, in.uv);
    var rgb = vec3<f32>(0.0);
    if t.a > 0.0 { rgb = t.rgb / t.a; }
    return filter_matrix(vec4<f32>(rgb, t.a), u.m, u.offset);
}
