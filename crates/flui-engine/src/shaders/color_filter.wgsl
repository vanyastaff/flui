import package::blend_math::blend_composite;

struct ImageSourceFilter {
    matrix: mat4x4<f32>,
    offset: vec4<f32>,
    color: vec4<f32>,
    kind: u32,
    mode: u32,
    padding: vec2<u32>,
}

fn premultiplied(straight: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(straight.rgb * straight.a, straight.a);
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

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let curve = pow((max(c, vec3<f32>(0.0)) + 0.055) / 1.055, vec3<f32>(2.4));
    return select(curve, c / 12.92, c <= vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let curve = 1.055 * pow(max(c, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(curve, 12.92 * c, c <= vec3<f32>(0.0031308));
}

fn filter_gamma(straight: vec4<f32>, direction: u32) -> vec4<f32> {
    var rgb: vec3<f32>;
    if direction == 0u { rgb = srgb_to_linear(straight.rgb); } else { rgb = linear_to_srgb(straight.rgb); }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * straight.a, straight.a);
}

// `source` blended over `destination`, both premultiplied, for layer effects and image draws alike,
// clamped to the unit range.
fn filter_mode(source: vec4<f32>, destination: vec4<f32>, mode: u32) -> vec4<f32> {
    return clamp(blend_composite(mode, source, destination, true), vec4<f32>(0.0), vec4<f32>(1.0));
}
