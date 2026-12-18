// Premultiplied 2x2 box/bilinear mipmap downsample for straight-alpha images (`Rgba8Unorm`, and
// `Rgba16Float` for one wider than sRGB, ADR-0470 §3).
//
// `TextureCache` stores decoded images in straight-alpha sRGB. Averaging straight RGB
// and alpha independently darkens pixels bordering transparent texels (`[1, 1, 1, 1]` and
// `[0, 0, 0, 0]` average to `[0.5, 0.5, 0.5, 0.5]`, which composites at quarter brightness).
// Downsampling in premultiplied space and converting back to straight alpha preserves edge chroma.
// The colour is not clamped: an `Rgba8Unorm` level saturates at its store, and an `Rgba16Float` one
// keeps the extended range its source holds.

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

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(source_texture, 0));
    let max_coord = max(dims - vec2<i32>(1), vec2<i32>(0));
    let pos = input.uv * vec2<f32>(dims) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(pos));
    let w = fract(pos);
    let t00 = textureLoad(source_texture, clamp(base, vec2<i32>(0), max_coord), 0);
    let t10 = textureLoad(source_texture, clamp(base + vec2<i32>(1, 0), vec2<i32>(0), max_coord), 0);
    let t01 = textureLoad(source_texture, clamp(base + vec2<i32>(0, 1), vec2<i32>(0), max_coord), 0);
    let t11 = textureLoad(source_texture, clamp(base + vec2<i32>(1, 1), vec2<i32>(0), max_coord), 0);
    let p00 = vec4<f32>(t00.rgb * t00.a, t00.a);
    let p10 = vec4<f32>(t10.rgb * t10.a, t10.a);
    let p01 = vec4<f32>(t01.rgb * t01.a, t01.a);
    let p11 = vec4<f32>(t11.rgb * t11.a, t11.a);
    let pm = mix(mix(p00, p10, w.x), mix(p01, p11, w.x), w.y);
    let rgb = select(
        vec3<f32>(0.0),
        pm.rgb / pm.a,
        pm.a > 0.0,
    );
    return vec4<f32>(rgb, pm.a);
}
