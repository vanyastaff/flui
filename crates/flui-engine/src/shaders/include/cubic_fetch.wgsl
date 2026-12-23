// The Mitchell cubic of `cubic.wgsl` read by a sampler, three fetches along an axis for its
// four taps, and the clamp that keeps a highlight. Shared by the image draws
// (`texture_sampled.wgsl`, `texture_walked.wgsl`, the clamp alone) and the image shader
// (`image_shader.wgsl`), whose assemblies in `shaders.rs` prepend this file.

/// The straight colours of the texels a cubic weighs, widened from `0..=1`: an extended
/// colour lies past either end (an HDR highlight, a channel outside sRGB).
struct ColorSpan {
    least: vec3<f32>,
    most: vec3<f32>,
}

fn unit_span() -> ColorSpan {
    return ColorSpan(vec3<f32>(0.0), vec3<f32>(1.0));
}

/// `span` with the colour of the premultiplied `texel` in it.
fn span_with(span: ColorSpan, texel: vec4<f32>) -> ColorSpan {
    let color = texel.rgb / max(texel.a, 1e-6);
    return ColorSpan(min(span.least, color), max(span.most, color));
}

/// A cubic's weighted sum made a premultiplied colour again, as `clamp_premultiplied` makes
/// it, with an overshoot stopped at the brightest colour of `span` and not at `1`: the range
/// reads the colour after this, and has to find a highlight as bright as it is.
fn clamp_to_span(sum: vec4<f32>, span: ColorSpan) -> vec4<f32> {
    let alpha = clamp(sum.a, 0.0, 1.0);
    return vec4<f32>(clamp(sum.rgb, span.least * alpha, span.most * alpha), alpha);
}

/// Where three fetches along an axis read the four taps of a cubic, in texels of the
/// level: `cell` is the index of the texel whose centre is at or before the sample. The two
/// middle weights are positive, so one fetch between the two texels, nearer the
/// heavier, weighs both; the outer ones are negative and are fetched at their centres.
fn cubic_places(cell: f32, weights: vec4<f32>) -> vec3<f32> {
    return cell + vec3<f32>(-0.5, 0.5 + weights.z / (weights.y + weights.z), 2.5);
}

/// The weights of the fetches at [`cubic_places`].
fn cubic_fetch_weights(weights: vec4<f32>) -> vec3<f32> {
    return vec3<f32>(weights.x, weights.y + weights.z, weights.w);
}
