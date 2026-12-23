// An image's range applied where it is sampled (ADR-0477 §2).
//
// Every shader that samples an `Image` applies it to straight colour, before the
// colour is filtered, tinted or shaded: `texture_image.wgsl` and the 3D shaders
// (`scene3d/pbr.wgsl` for `base_color_tex`, while metallic-roughness and normal maps
// stay linear data, and `scene3d/projective_card.wgsl`) to the interpolated sample,
// `image_shader.wgsl` to each texel before it is weighed. A texture that is no `Image`
// with a range (a layer's composite, a live 2D surface, an external texture) binds the
// SDR range, which returns the colour unchanged.
//
// The texel and the result are extended sRGB encoding with SDR white at 1.0,
// the working target's meaning, so blending, opacity and filters after the
// sample act on scene-referred values. Opacity scales the result, never the
// texel the gain is applied to: the offsets of a gain map are not linear in
// alpha.

// An image's range, as `ImageRangeParams` in `resources/image_range.rs` lays it
// out in six texels.
struct ImageRange {
    // 0: SDR, returned as it is. 1: HDR, scene-referred. 2: a one-channel gain
    // map, read from its red channel. 3: a gain map per colour channel.
    mode: u32,
    // log2 of the headroom the base and the alternate rendition are for.
    headroom_base: f32,
    headroom_alternate: f32,
    // Per channel in xyz; log2 for the gains.
    gain_min: vec3<f32>,
    gain_max: vec3<f32>,
    gamma: vec3<f32>,
    offset_base: vec3<f32>,
    offset_alternate: vec3<f32>,
}

// `shaders.rs` prepends `image_gain_map` (binding 3) and `image_range_params`
// (binding 4, a 6x1 `Rgba32Float` texture rather than a uniform buffer so the
// fragment stage stays within two uniform buffers) in the shader's texture
// group (`@group(1)` or `@group(0)`).

fn image_range() -> ImageRange {
    let head = textureLoad(image_range_params, vec2<i32>(0, 0), 0);
    var range: ImageRange;
    range.mode = u32(head.x);
    range.headroom_base = head.y;
    range.headroom_alternate = head.z;
    range.gain_min = textureLoad(image_range_params, vec2<i32>(1, 0), 0).xyz;
    range.gain_max = textureLoad(image_range_params, vec2<i32>(2, 0), 0).xyz;
    range.gamma = textureLoad(image_range_params, vec2<i32>(3, 0), 0).xyz;
    range.offset_base = textureLoad(image_range_params, vec2<i32>(4, 0), 0).xyz;
    range.offset_alternate = textureLoad(image_range_params, vec2<i32>(5, 0), 0).xyz;
    return range;
}

fn image_srgb_decode(v: vec3<f32>) -> vec3<f32> {
    let a = abs(v);
    let low = a / 12.92;
    let high = pow((a + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return sign(v) * select(high, low, a <= vec3<f32>(0.04045));
}

fn image_srgb_encode(v: vec3<f32>) -> vec3<f32> {
    let a = abs(v);
    let low = a * 12.92;
    // The base stays strictly positive so `pow` never reads zero in either arm.
    let high = 1.055 * pow(max(a, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return sign(v) * select(high, low, a <= vec3<f32>(0.0031308));
}

// The mip level of `image_gain_map` matching a base mip level of `level_texels`
// texels, so a minified gain-mapped image reads its map's downsampled level
// instead of aliasing level zero.
fn image_gain_map_lod(level_texels: vec2<f32>) -> f32 {
    let map_size = vec2<f32>(textureDimensions(image_gain_map, 0));
    let safe = max(level_texels, vec2<f32>(1.0));
    let ratio = max(map_size.x / safe.x, map_size.y / safe.y);
    return max(log2(max(ratio, 1.0)), 0.0);
}

// The weight `W` of an image's gain map on a window whose headroom over SDR white is
// `headroom`: `clamp((log2 h - Hb) / (Ha - Hb), 0, 1)` (ISO 21496-1), and `0`, at
// which the map is not read, for an image without one.
fn image_gain_weight(range: ImageRange, headroom: f32) -> f32 {
    if (range.mode < 2u) {
        return 0.0;
    }
    let span = range.headroom_alternate - range.headroom_base;
    return clamp((log2(max(headroom, 1.0)) - range.headroom_base) / span, 0.0, 1.0);
}

// The straight colour of an image as a window whose headroom over SDR white is
// `headroom` (`1` with no presentation blit) shows it.
//
// - An HDR colour on a window with no headroom, which has no presentation blit, has
//   all three channels scaled so the brightest is 1, which keeps the hue that a
//   per-channel clamp of the 8-bit target would shift. With headroom it is
//   returned as it is, and the blit maps it.
// - A gain map, sampled as `map` where `weight` (`image_gain_weight`) is not 0, is
//   applied per channel in linear light:
//   `(base + offset_base) * 2^(W * mix(gain_min, gain_max, map^(1/gamma))) - offset_alternate`.
//   At `W = 0` the base is returned.
fn image_rendition(
    range: ImageRange,
    color: vec3<f32>,
    map: vec4<f32>,
    weight: f32,
    headroom: f32,
) -> vec3<f32> {
    if (range.mode == 0u) {
        return color;
    }
    let linear = image_srgb_decode(color);
    if (range.mode == 1u) {
        let peak = max(linear.r, max(linear.g, linear.b));
        if (headroom > 1.0 || peak <= 1.0) {
            return color;
        }
        return image_srgb_encode(linear / peak);
    }
    if (weight <= 0.0) {
        return color;
    }
    let gained = clamp(select(map.rgb, map.rrr, range.mode == 2u), vec3<f32>(0.0), vec3<f32>(1.0));
    // `pow(0, x)` is undefined in WGSL: a zero sample takes the minimum gain.
    let shaped = select(
        pow(max(gained, vec3<f32>(1e-6)), vec3<f32>(1.0) / range.gamma),
        vec3<f32>(0.0),
        gained <= vec3<f32>(0.0),
    );
    let log_gain = mix(range.gain_min, range.gain_max, shaped);
    let rendition = (linear + range.offset_base) * exp2(weight * log_gain)
        - range.offset_alternate;
    return image_srgb_encode(rendition);
}

// The straight colour `texel` of an image at `uv`, for a window whose headroom is
// `headroom`, with its gain map read at `map_lod`.
//
// `textureSampleLevel` reads the map, so the call needs no uniform control flow.
fn image_sample_lod(
    texel: vec4<f32>,
    uv: vec2<f32>,
    map_sampler: sampler,
    headroom: f32,
    map_lod: f32,
) -> vec4<f32> {
    let range = image_range();
    // Before anything else: an image shader asks for four to sixteen texels of an image a
    // pixel, nearly all of them without a range.
    if (range.mode == 0u) {
        return texel;
    }
    let weight = image_gain_weight(range, headroom);
    var map = vec4<f32>(0.0);
    if (weight > 0.0) {
        map = textureSampleLevel(image_gain_map, map_sampler, uv, map_lod);
    }
    return vec4<f32>(image_rendition(range, texel.rgb, map, weight, headroom), texel.a);
}

fn image_sample(
    texel: vec4<f32>,
    uv: vec2<f32>,
    map_sampler: sampler,
    headroom: f32,
) -> vec4<f32> {
    return image_sample_lod(texel, uv, map_sampler, headroom, 0.0);
}
