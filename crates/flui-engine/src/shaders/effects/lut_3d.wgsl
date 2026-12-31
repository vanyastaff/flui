// 3D trilinear RGBA8 color cube lookup filter (`dimension^3`).

struct Lut3dUniforms {
    dimension: f32,
    _pad0: f32,
    /// From a texel written to the one of the source under it.
    shift: vec2<i32>,
}

@group(0) @binding(0)
var<uniform> u: Lut3dUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

@group(0) @binding(2)
var lut_sampler: sampler;

@group(0) @binding(3)
var lut_cube: texture_3d<f32>;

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
    if (alpha <= 1e-6) {
        return vec4<f32>(0.0);
    }
    let straight = clamp(src.rgb / alpha, vec3<f32>(0.0), vec3<f32>(1.0));
    let scale = (u.dimension - 1.0) / u.dimension;
    let bias = 0.5 / u.dimension;
    let uvw = straight * scale + vec3<f32>(bias);
    let graded = textureSampleLevel(lut_cube, lut_sampler, uvw, 0.0).rgb;
    return vec4<f32>(graded * alpha, alpha);
}
