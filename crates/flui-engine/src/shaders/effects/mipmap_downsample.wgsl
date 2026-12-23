// One level of an image's mip chain: the texels of the level before it averaged two by two,
// into `Rgba8Unorm`, `R8Unorm` or `Rgba16Float` (for an image wider than sRGB, ADR-0470 §3).
//
// `fs_plain` averages each channel by itself, which is the mean of premultiplied or opaque
// texels and of a gain map's channels. `fs_straight` is for texels that are not multiplied by
// their alpha: it weighs each colour by it and divides the sum by the summed alpha, since
// averaged apart from its alpha the colour of a transparent texel would darken its neighbours
// (`[1, 1, 1, 1]` and `[0, 0, 0, 0]` to `[0.5, 0.5, 0.5, 0.5]`, a quarter of the light).
// Neither clamps: an `Rgba8Unorm` level saturates at its store, and an `Rgba16Float` one keeps
// the extended range its source holds.

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@group(0) @binding(0)
var source_texture: texture_2d<f32>;

// Fullscreen oversized CCW triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    var output: VertexOutput;
    output.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    output.uv = vec2<f32>(x, y);
    return output;
}

// The four texels around one point of the level before, and where it lies between them.
struct Taps {
    t00: vec4<f32>,
    t10: vec4<f32>,
    t01: vec4<f32>,
    t11: vec4<f32>,
    between: vec2<f32>,
}

fn taps_at(uv: vec2<f32>) -> Taps {
    let dims = vec2<i32>(textureDimensions(source_texture, 0));
    let last = max(dims - vec2<i32>(1), vec2<i32>(0));
    let pos = uv * vec2<f32>(dims) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(pos));
    var taps: Taps;
    taps.t00 = textureLoad(source_texture, clamp(base, vec2<i32>(0), last), 0);
    taps.t10 = textureLoad(source_texture, clamp(base + vec2<i32>(1, 0), vec2<i32>(0), last), 0);
    taps.t01 = textureLoad(source_texture, clamp(base + vec2<i32>(0, 1), vec2<i32>(0), last), 0);
    taps.t11 = textureLoad(source_texture, clamp(base + vec2<i32>(1, 1), vec2<i32>(0), last), 0);
    taps.between = fract(pos);
    return taps;
}

fn mean(taps: Taps) -> vec4<f32> {
    return mix(
        mix(taps.t00, taps.t10, taps.between.x),
        mix(taps.t01, taps.t11, taps.between.x),
        taps.between.y,
    );
}

fn premultiplied(texel: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(texel.rgb * texel.a, texel.a);
}

@fragment
fn fs_plain(input: VertexOutput) -> @location(0) vec4<f32> {
    return mean(taps_at(input.uv));
}

@fragment
fn fs_straight(input: VertexOutput) -> @location(0) vec4<f32> {
    var taps = taps_at(input.uv);
    taps.t00 = premultiplied(taps.t00);
    taps.t10 = premultiplied(taps.t10);
    taps.t01 = premultiplied(taps.t01);
    taps.t11 = premultiplied(taps.t11);
    let sum = mean(taps);
    let rgb = select(vec3<f32>(0.0), sum.rgb / sum.a, sum.a > 0.0);
    return vec4<f32>(rgb, sum.a);
}
