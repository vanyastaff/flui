// 1D 256-entry per-channel RGBA8 color lookup table filter.

struct Lut1dUniforms {
    preserve_alpha: u32,
    _pad0: u32,
    /// From a texel written to the one of the source under it.
    shift: vec2<i32>,
}

@group(0) @binding(0)
var<uniform> u: Lut1dUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

@group(0) @binding(2)
var lut_sampler: sampler;

@group(0) @binding(3)
var lut_texture: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
}

// Fullscreen oversized CCW triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    var out: VertexOutput;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel_coord = vec2<i32>(in.position.xy) + u.shift;
    let src = textureLoad(src_texture, texel_coord, 0);
    let alpha = clamp(src.a, 0.0, 1.0);
    var straight = vec3<f32>(0.0);
    if (alpha > 1e-6) {
        straight = clamp(src.rgb / alpha, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let u_r = (straight.r * 255.0 + 0.5) / 256.0;
    let u_g = (straight.g * 255.0 + 0.5) / 256.0;
    let u_b = (straight.b * 255.0 + 0.5) / 256.0;
    let u_a = (alpha * 255.0 + 0.5) / 256.0;

    let mapped_r = textureSampleLevel(lut_texture, lut_sampler, vec2<f32>(u_r, 0.5), 0.0).r;
    let mapped_g = textureSampleLevel(lut_texture, lut_sampler, vec2<f32>(u_g, 0.5), 0.0).g;
    let mapped_b = textureSampleLevel(lut_texture, lut_sampler, vec2<f32>(u_b, 0.5), 0.0).b;
    let mapped_a = select(
        textureSampleLevel(lut_texture, lut_sampler, vec2<f32>(u_a, 0.5), 0.0).a,
        alpha,
        u.preserve_alpha != 0u,
    );
    return vec4<f32>(vec3<f32>(mapped_r, mapped_g, mapped_b) * mapped_a, mapped_a);
}
