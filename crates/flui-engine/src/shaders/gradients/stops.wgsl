// Gradient stops, shared by the boxes, the glyphs and the paths a gradient fills.
//
// Stops live in one `rgba32float` texture, `gradient_stops`, which `gradient_lookup!`
// (`shaders.rs`) binds where the including shader has room, two texels per stop: the
// stop colour as its ramp encodes it (`ColorRamp::encoded`), followed by the normalized stop
// position in `.x` and the stop colour in straight sRGB in `.yzw`; or a texel per point, under
// `EVEN_POINTS`. A gradient's first stop is counted in stops either way, and its count is that of
// what it has.
const GRADIENT_STOP_ROW_TEXELS: u32 = 1024u;

struct GradientStop {
    color: vec4<f32>,
    position: f32,
    srgb: vec3<f32>,
}

fn gradientStopTexel(texel: u32) -> vec4<f32> {
    let at = vec2<u32>(texel % GRADIENT_STOP_ROW_TEXELS, texel / GRADIENT_STOP_ROW_TEXELS);
    return textureLoad(gradient_stops, at, 0);
}

fn gradientStop(index: u32) -> GradientStop {
    let texel = index * 2u;
    let place = gradientStopTexel(texel + 1u);
    return GradientStop(gradientStopTexel(texel), place.x, place.yzw);
}

// The sRGB transfer, mirrored through zero so an extended channel keeps its sign
// (ADR-0470 §1).
fn linearToSrgb(rgb: vec3<f32>) -> vec3<f32> {
    let magnitude = abs(rgb);
    let curve = 1.055 * pow(max(magnitude, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(sign(rgb) * curve, rgb * 12.92, magnitude <= vec3<f32>(0.0031308));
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

// A gradient whose stops are points of straight sRGB at even steps from 0 to 1, one a texel
// (ADR-0525).
const EVEN_POINTS: u32 = 3u;

// How a gradient's stops are encoded, of its flags word (`pack_gradient_flags`): the colour
// space in the low two bits, sRGB `0`, linear sRGB `1` and Oklab `2`, and whether the colour
// is multiplied by its alpha above them; or `EVEN_POINTS`.
fn gradientEncoding(flags: u32) -> u32 {
    return (flags >> 2u) & 7u;
}

// A colour of a gradient as its ramp encodes it, with the range its channels keep in straight
// sRGB: `0.0..=1.0` and the two stops it lies between span together, as `Color::lerp` clips.
struct GradientMix {
    color: vec4<f32>,
    low: vec3<f32>,
    high: vec3<f32>,
}

fn gradientMix(before: GradientStop, after: GradientStop, share: f32) -> GradientMix {
    return GradientMix(
        mix(before.color, after.color, share),
        min(min(before.srgb, after.srgb), vec3<f32>(0.0)),
        max(max(before.srgb, after.srgb), vec3<f32>(1.0)),
    );
}

// A mixed colour back in straight sRGB. A mix in sRGB or linear sRGB lies between its stops,
// and one in Oklab may leave them: the middle of sRGB blue and green is outside sRGB.
fn decodeGradientColor(mixed: GradientMix, encoding: u32) -> vec4<f32> {
    let a = clamp(mixed.color.a, 0.0, 1.0);
    var straight = mixed.color.rgb;
    if ((encoding & 4u) != 0u) {
        if (a <= 1e-6) {
            return vec4<f32>(0.0, 0.0, 0.0, 0.0);
        }
        straight = straight / a;
    }
    let color_space = encoding & 3u;
    if (color_space == 0u) {
        return vec4<f32>(straight, a);
    }
    let is_oklab = color_space == 2u;
    let srgb = linearToSrgb(select(straight, oklabToLinearSrgb(straight), is_oklab));
    return vec4<f32>(select(srgb, clamp(srgb, mixed.low, mixed.high), is_oklab), a);
}

// The colour of a gradient at `t`: that of the last stop there, the first stop's before it and
// the last stop's after it, so a hard edge at either end shows both its colours
// (`ColorRamp::color_at`).
fn interpolateGradientRaw(t: f32, stop_count: u32, stop_offset: u32) -> GradientMix {
    if (stop_count == 0u) {
        return GradientMix(vec4<f32>(0.0, 0.0, 0.0, 1.0), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    // The first stop from the second on whose place is past `t`, by halves, or the last.
    let last = stop_count - 1u;
    var lo: u32 = min(1u, last);
    var hi: u32 = last;
    for (var iter: u32 = 0u; iter < 16u; iter++) {
        if (lo >= hi) {
            break;
        }
        let mid: u32 = (lo + hi) >> 1u;
        let mid_pos: f32 = gradientStopTexel((stop_offset + mid) * 2u + 1u).x;
        if (mid_pos <= t) {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }

    // Each of the two is read at one place: Direct3D's compiler writes out every read.
    var before = gradientStop(stop_offset + max(lo, 1u) - 1u);
    var after = gradientStop(stop_offset + lo);
    if (t < before.position) {
        after = before;
    } else if (t >= after.position) {
        before = after;
    }
    // Apart, unless by so little that the device rounds it to none.
    let range = after.position - before.position;
    return gradientMix(before, after, select(0.0, (t - before.position) / range, range > 0.0));
}

// The colour at `t` of `count` points, two or more, the first of them where the stop
// `first_stop` would stand.
fn mixGradientPoints(t: f32, count: u32, first_stop: u32) -> vec4<f32> {
    let steps = f32(count - 1u);
    let place = clamp(t, 0.0, 1.0) * steps;
    let before = min(floor(place), steps - 1.0);
    let texel = first_stop * 2u + u32(before);
    return mix(gradientStopTexel(texel), gradientStopTexel(texel + 1u), place - before);
}

// `color` with noise of at most 0.4 of a step of eight bits on its encoded channels (ADR-0525 §4), the
// same on each. An opaque colour of eight bits is written as it is, since a card may round a value
// 0.6 of a step away. The noise is interleaved gradient noise (J. Jimenez, "Next Generation Post
// Processing in Call of Duty: Advanced Warfare", 2014), whose neighbours are far apart, in the pixel
// `world_pos` lies in: that of the page and not of the attachment, so a layer drawn in part, whose
// texture begins elsewhere, keeps it. It does not depend on the target's format. No channel crosses
// zero, and none is clamped above, so an extended stop keeps its range.
fn ditherGradientColor(color: vec4<f32>, world_pos: vec2<f32>) -> vec4<f32> {
    let pixel = floor(world_pos) + 0.5;
    let along = dot(pixel, vec2<f32>(0.06711056, 0.00583715));
    let noise = 0.8 * (fract(52.9829189 * fract(along)) - 0.5) / 255.0;
    let kept = max(abs(color.rgb) + vec3<f32>(noise), vec3<f32>(0.0));
    return vec4<f32>(select(-kept, kept, color.rgb >= vec3<f32>(0.0)), color.a);
}

// The straight sRGB-encoded colour of a gradient at `t`, dithered in the pixel `world_pos` lies in.
fn interpolateGradientInSpace(
    t: f32,
    stop_count: u32,
    stop_offset: u32,
    encoding: u32,
    world_pos: vec2<f32>,
) -> vec4<f32> {
    var color: vec4<f32>;
    if (encoding == EVEN_POINTS) {
        color = mixGradientPoints(t, stop_count, stop_offset);
    } else {
        color = decodeGradientColor(interpolateGradientRaw(t, stop_count, stop_offset), encoding);
    }
    return ditherGradientColor(color, world_pos);
}
