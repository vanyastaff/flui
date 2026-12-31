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

// A matrix of colours over straight RGBA, held to the unit range. No sum overflows: `columns_of` bounds the
// numbers of the matrix.
fn matrix_of(straight: vec4<f32>, m: mat4x4<f32>, offset: vec4<f32>) -> vec4<f32> {
    return clamp(m * straight + offset, vec4<f32>(0.0), vec4<f32>(1.0));
}

fn filter_matrix(straight: vec4<f32>, m: mat4x4<f32>, offset: vec4<f32>) -> vec4<f32> {
    return premultiplied(matrix_of(straight, m, offset));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let curve = pow((max(c, vec3<f32>(0.0)) + 0.055) / 1.055, vec3<f32>(2.4));
    return select(curve, c / 12.92, c <= vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let curve = 1.055 * pow(max(c, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(curve, 12.92 * c, c <= vec3<f32>(0.0031308));
}

fn gamma_of(straight: vec4<f32>, direction: u32) -> vec4<f32> {
    var rgb: vec3<f32>;
    if direction == 0u { rgb = srgb_to_linear(straight.rgb); } else { rgb = linear_to_srgb(straight.rgb); }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), straight.a);
}

fn filter_gamma(straight: vec4<f32>, direction: u32) -> vec4<f32> {
    return premultiplied(gamma_of(straight, direction));
}

// `source` blended over `destination`, both premultiplied, for layer effects and image draws alike,
// clamped to the unit range.
fn filter_mode(source: vec4<f32>, destination: vec4<f32>, mode: u32) -> vec4<f32> {
    return clamp(blend_composite(mode, source, destination, true), vec4<f32>(0.0), vec4<f32>(1.0));
}
