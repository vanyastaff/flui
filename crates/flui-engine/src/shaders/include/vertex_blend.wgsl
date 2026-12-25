// How a mesh's vertex colour, the destination, combines with what its paint is at a pixel, the
// source, by a mode of `VertexBlendMode` (`VertexBlendFactors`, `pipelines/fragment_program.rs`).

// `source` and `color` are premultiplied, and so is the answer. What each weighs is a line over
// the other's alpha, `factors.xy` for the source and `factors.zw` for the colour; `product` is
// what their product does. No channel leaves the range of the alpha further than one of the two does:
// a sum is held to it, and a colour past sRGB keeps its range.
fn blendVertexColor(
    source: vec4<f32>,
    color: vec4<f32>,
    factors: vec4<f32>,
    product: f32,
) -> vec4<f32> {
    let sum = source * (factors.x + factors.y * color.a)
        + color * (factors.z + factors.w * source.a)
        + source * color * product;
    let alpha = clamp(sum.a, 0.0, 1.0);
    let least = min(vec3<f32>(0.0), min(source.rgb, color.rgb));
    let most = max(vec3<f32>(alpha), max(source.rgb, color.rgb));
    return vec4<f32>(clamp(sum.rgb, least, most), alpha);
}
