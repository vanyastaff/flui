// cubic.wgsl
//
// The Mitchell-Netravali cubic every bicubic read of the engine weighs its 16
// taps by: the resample filter (`effects/resample.wgsl`, which imports it as a
// WESL module) and the `FilterQuality::High` magnification of an image draw
// (`texture_sampled.wgsl`, `texture_walked.wgsl`) and of a tiled image (`include/tiled_read.wgsl`),
// whose assemblies in `shaders.rs` prepend this file (ADR-0457 §1).
//
// Taps are premultiplied before they are weighed: a cubic over straight
// colour gives the transparent neighbour of an opaque texel its colour.

/// Mitchell-Netravali `B` and `C` of `FilterQuality::High`: `1/3` each, Skia's
/// `SkCubicResampler::Mitchell()`.
const MITCHELL_B: f32 = 0.33333334;
const MITCHELL_C: f32 = 0.33333334;

/// The weights of the taps at offsets `-1, 0, 1, 2` from the texel whose centre
/// is `t` texels before the sample, `0 <= t < 1`, for the cubic of `b` and `c`.
/// They sum to one; the outer two are negative for `C > 0`.
fn mitchell_weights(t: f32, b: f32, c: f32) -> vec4<f32> {
    let t2 = t * t;
    let t3 = t2 * t;

    let p0 = (12.0 - 9.0 * b - 6.0 * c);
    let p2 = (-18.0 + 12.0 * b + 6.0 * c);
    let p3 = (6.0 - 2.0 * b);

    let q0 = (-b - 6.0 * c);
    let q1 = (6.0 * b + 30.0 * c);
    let q2 = (-12.0 * b - 48.0 * c);
    let q3 = (8.0 * b + 24.0 * c);

    // Distances for offsets (-1, 0, 1, 2) are (1 + t, t, 1 - t, 2 - t).
    let d0 = 1.0 + t;
    let w0 = (q0 * d0 * d0 * d0 + q1 * d0 * d0 + q2 * d0 + q3) * (1.0 / 6.0);
    let w1 = (p0 * t3 + p2 * t2 + p3) * (1.0 / 6.0);
    let d2 = 1.0 - t;
    let w2 = (p0 * d2 * d2 * d2 + p2 * d2 * d2 + p3) * (1.0 / 6.0);
    let d3 = 2.0 - t;
    let w3 = (q0 * d3 * d3 * d3 + q1 * d3 * d3 + q2 * d3 + q3) * (1.0 / 6.0);
    return vec4<f32>(w0, w1, w2, w3);
}

/// Whether a `FilterQuality::High` read takes the cubic: the larger singular
/// value of the map from a pixel step (`texel_dx`, `texel_dy`, in texels) to a
/// texel step is below `0.999`, so the draw magnifies along both axes. A map
/// stretched along one axis and compressed along the other reads the
/// minifying path, whose chain averages the compressed axis. A draw at one
/// texel per pixel, whose derivatives round to either side of one, keeps the
/// bilinear taps, which read a texel centre as that texel: the cubic weighs its
/// neighbours by `1/18` there and would soften an unscaled image.
fn magnifies_for_cubic(texel_dx: vec2<f32>, texel_dy: vec2<f32>) -> bool {
    let xx = dot(texel_dx, texel_dx);
    let yy = dot(texel_dy, texel_dy);
    let xy = dot(texel_dx, texel_dy);
    let spread = sqrt((xx - yy) * (xx - yy) + 4.0 * xy * xy);
    let largest = sqrt(max(0.5 * (xx + yy + spread), 0.0));
    return largest < 0.999;
}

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

/// A cubic's weighted sum of premultiplied taps made a premultiplied colour again: the negative
/// lobes can push alpha out of `0..=1`, and a channel past the colours that were weighed. Alpha is
/// clamped first, then each channel to what `span` holds of it, so an overshoot stops at the
/// brightest texel and a highlight stays as bright as it is.
fn clamp_to_span(sum: vec4<f32>, span: ColorSpan) -> vec4<f32> {
    let alpha = clamp(sum.a, 0.0, 1.0);
    return vec4<f32>(clamp(sum.rgb, span.least * alpha, span.most * alpha), alpha);
}
