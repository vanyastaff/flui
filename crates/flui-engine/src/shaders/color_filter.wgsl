import package::blend_math::blend_composite;

struct ImageSourceFilter {
    matrix: mat4x4<f32>,
    offset: vec4<f32>,
    color: vec4<f32>,
    kind: u32,
    mode: u32,
    padding: vec2<u32>,
}

// A premultiplied colour as straight RGBA, the space `filter_matrix` and
// `filter_gamma` read. A transparent colour is black.
fn straightened(premultiplied: vec4<f32>) -> vec4<f32> {
    var rgb = vec3<f32>(0.0);
    if premultiplied.a > 0.0 {
        rgb = premultiplied.rgb / premultiplied.a;
    }
    return vec4<f32>(rgb, premultiplied.a);
}

fn matrix_channel(straight: vec4<f32>, weights: vec4<f32>, offset: f32) -> f32 {
    // WGSL permits indeterminate results after overflow, even with a later
    // clamp. Bound the dot product and guard rescaling instead. Inputs and
    // coefficients are finite; straight channels are normalized. Cancellation
    // still has f32 precision and the device's subnormal behavior.
    let magnitudes = abs(weights);
    let scale = max(1.0, max(abs(offset), max(max(magnitudes.x, magnitudes.y), max(magnitudes.z, magnitudes.w))));
    let weighted = dot(weights / scale, straight);
    if weighted == 0.0 { return clamp(offset, 0.0, 1.0); }
    let sum = weighted + offset / scale;
    if sum <= 0.0 { return 0.0; }
    if sum >= 1.0 / scale { return 1.0; }
    return sum * scale;
}

fn filter_matrix(straight: vec4<f32>, m: mat4x4<f32>, offset: vec4<f32>) -> vec4<f32> {
    let rows = transpose(m);
    let value = vec4<f32>(matrix_channel(straight, rows[0], offset.x),
                          matrix_channel(straight, rows[1], offset.y),
                          matrix_channel(straight, rows[2], offset.z),
                          matrix_channel(straight, rows[3], offset.w));
    return vec4<f32>(value.rgb * value.a, value.a);
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { return c / 12.92; }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 { return 12.92 * c; }
    return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

fn filter_gamma(straight: vec4<f32>, direction: u32) -> vec4<f32> {
    var rgb: vec3<f32>;
    if direction == 0u { rgb = vec3<f32>(srgb_to_linear(straight.r), srgb_to_linear(straight.g), srgb_to_linear(straight.b)); }
    else { rgb = vec3<f32>(linear_to_srgb(straight.r), linear_to_srgb(straight.g), linear_to_srgb(straight.b)); }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * straight.a, straight.a);
}

// `ColorFilter::Mode` of a straight filter color `src` over a premultiplied
// texel `dst`, for layer effects and image draws alike, clamped to the
// unit range.
fn filter_mode(src: vec4<f32>, dst: vec4<f32>, mode: u32) -> vec4<f32> {
    let source = vec4<f32>(src.rgb * src.a, src.a);
    return clamp(blend_composite(mode, source, dst, true), vec4<f32>(0.0), vec4<f32>(1.0));
}

// `Canvas::draw_atlas` sprite colour blend: the interpolated premultiplied
// image sample `src` combined with the straight sprite colour `dst_straight`.
fn filter_sprite_mode(src: vec4<f32>, dst_straight: vec4<f32>, mode: u32) -> vec4<f32> {
    let dst = vec4<f32>(dst_straight.rgb * dst_straight.a, dst_straight.a);
    return clamp(blend_composite(mode, src, dst, true), vec4<f32>(0.0), vec4<f32>(1.0));
}
