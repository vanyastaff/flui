// Gradient stops, shared by the linear, radial and sweep gradients.
//
// Stops live in one `rgba32float` texture, two texels per stop: the encoded
// stop colour (sRGB straight, premultiplied Linear sRGB, or premultiplied
// Oklab), followed by the normalized stop position in `.x`.
const GRADIENT_STOP_ROW_TEXELS: u32 = 1024u;

struct GradientStop {
    color: vec4<f32>,
    position: f32,
}

@group(1) @binding(0)
var gradient_stops: texture_2d<f32>;

fn gradientStopTexel(texel: u32) -> vec4<f32> {
    let at = vec2<u32>(texel % GRADIENT_STOP_ROW_TEXELS, texel / GRADIENT_STOP_ROW_TEXELS);
    return textureLoad(gradient_stops, at, 0);
}

fn gradientStop(index: u32) -> GradientStop {
    let texel = index * 2u;
    return GradientStop(gradientStopTexel(texel), gradientStopTexel(texel + 1u).x);
}

fn linearToSrgbChannel(c: f32) -> f32 {
    let clamped = max(c, 0.0);
    if (clamped <= 0.0031308) {
        return clamped * 12.92;
    }
    return 1.055 * pow(clamped, 1.0 / 2.4) - 0.055;
}

fn linearToSrgbVec3(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linearToSrgbChannel(rgb.x),
        linearToSrgbChannel(rgb.y),
        linearToSrgbChannel(rgb.z),
    );
}

fn oklabToLinearSrgb(lab: vec3<f32>) -> vec3<f32> {
    let l_ = lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z;
    let m_ = lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z;
    let s_ = lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z;
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    return vec3<f32>(
         4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    );
}

// Decode interpolated stop color back to straight sRGB (`0` = sRGB, `1` = LinearSrgb, `2` = Oklab).
fn decodeGradientColor(mixed: vec4<f32>, color_space: u32) -> vec4<f32> {
    if (color_space == 0u) {
        return mixed;
    }
    let a = clamp(mixed.a, 0.0, 1.0);
    if (a <= 1e-6) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let unpremul = mixed.rgb / a;
    if (color_space == 1u) {
        let srgb = clamp(linearToSrgbVec3(unpremul), vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(srgb, a);
    }
    let lin = oklabToLinearSrgb(unpremul);
    let srgb = clamp(linearToSrgbVec3(lin), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(srgb, a);
}

fn interpolateGradientRaw(t: f32, stop_count: u32, stop_offset: u32) -> vec4<f32> {
    let t_clamped = clamp(t, 0.0, 1.0);

    if (stop_count == 0u) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let first_stop = gradientStop(stop_offset);
    if (stop_count == 1u || t_clamped <= first_stop.position) {
        return first_stop.color;
    }

    if (stop_count == 2u) {
        let next_stop = gradientStop(stop_offset + 1u);
        if (t_clamped >= next_stop.position) {
            return next_stop.color;
        }
        let range = next_stop.position - first_stop.position;
        if (range > 0.0) {
            return mix(first_stop.color, next_stop.color, (t_clamped - first_stop.position) / range);
        }
        return next_stop.color;
    }

    // O(log N) lower-bound binary search finding the first index `lo >= 1`
    // where `stop[lo].position >= t_clamped` (matches sequential scan tie-breaking).
    var lo: u32 = 1u;
    var hi: u32 = stop_count;
    for (var iter: u32 = 0u; iter < 16u; iter++) {
        if (lo >= hi) {
            break;
        }
        let mid: u32 = (lo + hi) >> 1u;
        let mid_pos: f32 = gradientStopTexel((stop_offset + mid) * 2u + 1u).x;
        if (mid_pos < t_clamped) {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }

    if (lo >= stop_count) {
        return gradientStop(stop_offset + stop_count - 1u).color;
    }
    let prev_stop = gradientStop(stop_offset + lo - 1u);
    let next_stop = gradientStop(stop_offset + lo);
    let range = next_stop.position - prev_stop.position;
    if (range > 0.0) {
        return mix(prev_stop.color, next_stop.color, (t_clamped - prev_stop.position) / range);
    }
    return next_stop.color;
}

fn interpolateGradientInSpace(
    t: f32,
    stop_count: u32,
    stop_offset: u32,
    color_space: u32,
) -> vec4<f32> {
    let raw = interpolateGradientRaw(t, stop_count, stop_offset);
    return decodeGradientColor(raw, color_space);
}

fn interpolateGradient(t: f32, stop_count: u32, stop_offset: u32) -> vec4<f32> {
    return interpolateGradientRaw(t, stop_count, stop_offset);
}
