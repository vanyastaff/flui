// The image a draw of `texture_instanced.wgsl` samples: its texels averaged over
// the pixel's footprint, the image's range, its colour filter, then its tint.
//
// The map from pixels to texels is affine, so the level, the points along the
// footprint and the texels a crop may read are the same at every pixel. The host
// works them out once a draw (`record::texel_read`) and no fragment does.
//
// The assembly supplies `read_level` and `read_cubic`, which read a level through
// the sampler (`texture_sampled.wgsl`) or texel by texel (`texture_walked.wgsl`),
// and `filterSampledImage`. Needs `image_sample.wgsl` beside it.

// An instance's read, as `TexelRead::bits` packs it.
const READ_LEVEL_MASK: u32 = 15u;
// One less than the points averaged along the longer axis of the footprint.
const READ_POINTS_SHIFT: u32 = 4u;
// The longer axis is the step down a row and not across a column.
const READ_ALONG_Y: u32 = 64u;
const READ_KERNEL_SHIFT: u32 = 7u;
// The alpha channel holds no alpha: every texel is opaque.
const READ_OPAQUE: u32 = 512u;
// The image has a range, which its sample passes through.
const READ_RANGED: u32 = 1024u;
// The share of the level after `READ_LEVEL_MASK`'s, in 1/65536.
const READ_SHARE_SHIFT: u32 = 16u;

const KERNEL_BILINEAR: u32 = 0u;
const KERNEL_NEAREST: u32 = 1u;
const KERNEL_CUBIC: u32 = 2u;

fn read_kernel(read: u32) -> u32 {
    return (read >> READ_KERNEL_SHIFT) & 3u;
}

fn read_share(read: u32) -> f32 {
    return f32(read >> READ_SHARE_SHIFT) / 65536.0;
}

// The points of a pixel's footprint: `count` of them, `step` apart about the pixel's own.
struct Points {
    first: vec2<f32>,
    step: vec2<f32>,
    count: u32,
}

// Where a point reads: the point, or the centre of the texel it falls in where the
// draw shows one texel a point.
fn read_at(in: VertexOutput, uv: vec2<f32>) -> vec2<f32> {
    if (read_kernel(in.read) != KERNEL_NEAREST) {
        return uv;
    }
    let size = vec2<f32>(textureDimensions(texture_view, 0));
    return (floor(uv * size) + vec2<f32>(0.5)) / size;
}

// The straight colours of the texels a cubic weighs, widened from `0..=1`: an extended
// colour lies past either end (an HDR highlight, a channel outside sRGB).
struct ColorSpan {
    least: vec3<f32>,
    most: vec3<f32>,
}

fn unit_span() -> ColorSpan {
    return ColorSpan(vec3<f32>(0.0), vec3<f32>(1.0));
}

// `span` with the colour of the premultiplied `texel` in it.
fn span_with(span: ColorSpan, texel: vec4<f32>) -> ColorSpan {
    let color = texel.rgb / max(texel.a, 1e-6);
    return ColorSpan(min(span.least, color), max(span.most, color));
}

// A cubic's weighted sum made a premultiplied colour again, as `clamp_premultiplied` makes
// it, with an overshoot stopped at the brightest colour of `span` and not at `1`: the range
// reads the colour after this, and has to find a highlight as bright as it is.
fn clamp_to_span(sum: vec4<f32>, span: ColorSpan) -> vec4<f32> {
    let alpha = clamp(sum.a, 0.0, 1.0);
    return vec4<f32>(clamp(sum.rgb, span.least * alpha, span.most * alpha), alpha);
}

fn read_point(in: VertexOutput, uv: vec2<f32>) -> vec4<f32> {
    if (read_kernel(in.read) == KERNEL_CUBIC) {
        return read_cubic(in, uv);
    }
    let level = i32(in.read & READ_LEVEL_MASK);
    let color = read_level(in, uv, in.near, level);
    let share = read_share(in.read);
    if (share == 0.0) {
        return color;
    }
    return mix(color, read_level(in, uv, in.far, level + 1), share);
}

// The interpolated premultiplied `color` as the window shows the image's range. A gain
// map is averaged over the points the colour was, at the level of its own that has the
// texels of the level read.
fn ranged(in: VertexOutput, points: Points, color: vec4<f32>) -> vec4<f32> {
    let range = image_range();
    let weight = image_gain_weight(range, in.headroom);
    var map = vec4<f32>(0.0);
    if (weight > 0.0) {
        let level = f32(in.read & READ_LEVEL_MASK) + read_share(in.read);
        let size = vec2<f32>(textureDimensions(texture_view, 0)) * exp2(-level);
        let lod = image_gain_map_lod(size);
        for (var point = 0u; point < points.count; point = point + 1u) {
            let at = clamp(
                read_at(in, points.first + f32(point) * points.step),
                in.near.xy,
                in.near.zw,
            );
            map = map + textureSampleLevel(image_gain_map, texture_sampler, at, lod);
        }
        map = map / f32(points.count);
    }
    if (color.a <= 0.0) {
        return color;
    }
    let shown = image_rendition(range, color.rgb / color.a, map, weight, in.headroom);
    return vec4<f32>(shown * color.a, color.a);
}

fn sampledImage(in: VertexOutput) -> vec4<f32> {
    // wgsl-uniformity: the derivatives are taken here, before the first branch
    // on the per-instance read, which is not uniform; Tint refuses a derivative
    // under it even where naga accepts one.
    let across = dpdx(in.uv);
    let down = dpdy(in.uv);
    var points = Points(in.uv, vec2<f32>(0.0), 1u);
    let more = (in.read >> READ_POINTS_SHIFT) & 3u;
    var color: vec4<f32>;
    if (more == 0u) {
        color = read_point(in, read_at(in, in.uv));
    } else {
        points.count = more + 1u;
        points.step = select(across, down, (in.read & READ_ALONG_Y) != 0u) / f32(points.count);
        points.first = in.uv - points.step * (0.5 * f32(more));
        for (var point = 0u; point < points.count; point = point + 1u) {
            color = color + read_point(in, points.first + f32(point) * points.step);
        }
        color = color / f32(points.count);
    }
    if ((in.read & READ_OPAQUE) != 0u) {
        color.a = 1.0;
    }
    if ((in.read & READ_RANGED) != 0u) {
        color = ranged(in, points, color);
    }
    return filterSampledImage(color) * in.tint;
}

fn folded_image(in: VertexOutput) -> vec4<f32> {
    return fold_clip(sampledImage(in), in);
}
