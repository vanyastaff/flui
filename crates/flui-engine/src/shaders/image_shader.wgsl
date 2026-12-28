// Tiled and affine-transformed `Shader::Image` over a rounded quad, a mesh's
// triangles, the tiles of a path, or a textured mesh whose vertices name the point the image is
// sampled at and a colour the sample is combined with (ADR-0457 §2).
//
// The image has a texture of its own, so the sampler tiles it: it wraps, mirrors
// or clamps the texels it interpolates at every level (ADR-0501 §6).
//
// Prepended with `include/clip.wgsl` and what it reads, `cubic.wgsl`,
// `include/cubic_fetch.wgsl`, `include/image_sample.wgsl`, whose range is bound at group 1,
// bindings 3 and 4, and `include/coverage_premultiplied.wgsl`, followed by the entry points of
// `include/fragment_folded.wgsl` and `include/fragment_isolated.wgsl`, and beside
// `image_shader_shape.wgsl` or `image_shader_tiles.wgsl`, which give the vertices and the coverage.
struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
    // The window's headroom over SDR white (`GpuReplay::output_headroom`). Its
    // size makes the block 32 bytes: WebGL2 and ANGLE bind a uniform block in
    // multiples of 16.
    @size(16) headroom: f32,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct ImageShaderUniforms {
    bounds: vec4<f32>,
    // The box's; of the tiles of a path, `[1 / units, x, y, 0]`: a point of tile space over the
    // tile units, from where its origin lies in the bounds; or of a textured mesh how its vertex
    // colour is combined (`blendVertexColor`).
    corner_radii: vec4<f32>,
    corner_radii_y: vec4<f32>,
    transform: vec4<f32>,
    transform_translate: vec4<f32>,
    // Inverse shader matrix mapping local `(x, y)` to image pixel `(img_x, img_y)`.
    inv_row0: vec4<f32>,
    inv_row1: vec4<f32>,
    // `[img_w, img_h, opacity, product]`, `product` of `blendVertexColor`.
    image_meta: vec4<f32>,
    // `[tile_x, tile_y, 0, bits]`: the `FLAG_*` bits below, and in bits 16 to 23
    // how many levels of the chain are read (`FilterQuality::Medium` and
    // `High`), `0` or `1` for level zero alone. The host counts them: GLSL ES
    // 3.0 and WebGL2 have no query for them (`textureNumLevels`).
    flags: vec4<u32>,
    // The shape that cuts the fill.
    clip: ClipShape,
}

// `FilterQuality::None`: the nearest texel, by `img_sampler`.
const FLAG_NEAREST: u32 = 1u;
// A textured mesh's vertex colours combine with the sample by the vertex
// blend mode.
const FLAG_VERTEX_COLORS: u32 = 2u;
// `FilterQuality::High`: the Mitchell cubic of level zero where the draw
// magnifies along both axes.
const FLAG_BICUBIC: u32 = 4u;
// The texels are not multiplied by their alpha, so the shader weighs them in the
// sampler's place.
const FLAG_STRAIGHT: u32 = 8u;
// The image has a range, which its sample passes through.
const FLAG_RANGED: u32 = 16u;
const MIP_LEVELS_SHIFT: u32 = 16u;
const TILE_DECAL: u32 = 3u;

@group(1) @binding(0)
var img_sampler: sampler;

@group(1) @binding(1)
var img_tex: texture_2d<f32>;

@group(2) @binding(0)
var<uniform> img_u: ImageShaderUniforms;

fn buildVertexOutput(local_pos: vec2<f32>) -> VertexOutput {
    let world_pos = mat2x2<f32>(img_u.transform.xy, img_u.transform.zw) * local_pos + img_u.transform_translate.xy;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    var out: VertexOutput;
    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.world_pos = world_pos;
    out.local_pos = local_pos;
    out.headroom = viewport.headroom;
    return out;
}

// The share of a bilinear read at `position` of a level of `size` texels that
// falls inside a decal image: the texels past its edge are transparent.
fn decalShare(position: vec2<f32>, size: vec2<f32>) -> f32 {
    let inside = clamp(position + 0.5, vec2<f32>(0.0), vec2<f32>(1.0))
        * clamp(size - position + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    let decal = img_u.flags.xy == vec2<u32>(TILE_DECAL);
    let share = select(vec2<f32>(1.0), inside, decal);
    return share.x * share.y;
}

fn premultipliedTexel(centre: vec2<f32>, level: i32) -> vec4<f32> {
    let straight = textureSampleLevel(img_tex, img_sampler, centre, f32(level));
    return vec4<f32>(straight.rgb * straight.a, straight.a);
}

// What the sampler reads of premultiplied texels, of straight ones: each is
// multiplied by its alpha before it is weighed. The sampler still tiles them: read at
// its centre, a texel is weighed alone.
fn weighedLevel(position: vec2<f32>, size: vec2<f32>, level: i32) -> vec4<f32> {
    let corner = floor(position - vec2<f32>(0.5));
    let t = position - vec2<f32>(0.5) - corner;
    let first = (corner + vec2<f32>(0.5)) / size;
    let next = (corner + vec2<f32>(1.5)) / size;
    let top = mix(
        premultipliedTexel(first, level),
        premultipliedTexel(vec2<f32>(next.x, first.y), level),
        t.x,
    );
    let bottom = mix(
        premultipliedTexel(vec2<f32>(first.x, next.y), level),
        premultipliedTexel(next, level),
        t.x,
    );
    return mix(top, bottom, t.y);
}

// The premultiplied colour of a level interpolated at `uv`, a decal's edge left to
// the caller.
fn interpolatedLevel(uv: vec2<f32>, size: vec2<f32>, level: i32) -> vec4<f32> {
    if ((img_u.flags.w & FLAG_STRAIGHT) != 0u) {
        return weighedLevel(uv * size, size, level);
    }
    return textureSampleLevel(img_tex, img_sampler, uv, f32(level));
}

fn readLevel(uv: vec2<f32>, level: i32) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(img_tex, level));
    return interpolatedLevel(uv, size, level) * decalShare(uv * size, size);
}

// The texel `uv` falls in: `img_sampler` is the nearest one, and tiles.
fn nearestImage(uv: vec2<f32>) -> vec4<f32> {
    let outside = (uv < vec2<f32>(0.0)) | (uv >= vec2<f32>(1.0));
    if (any(outside & (img_u.flags.xy == vec2<u32>(TILE_DECAL)))) {
        return vec4<f32>(0.0);
    }
    let color = textureSampleLevel(img_tex, img_sampler, uv, 0.0);
    if ((img_u.flags.w & FLAG_STRAIGHT) != 0u) {
        return vec4<f32>(color.rgb * color.a, color.a);
    }
    return color;
}

// The weights of the taps of an axis of a cubic, those of a decal's texels past its
// edge gone.
fn cubicWeights(weights: vec4<f32>, first: f32, size: f32, tile: u32) -> vec4<f32> {
    if (tile != TILE_DECAL) {
        return weights;
    }
    let taps = first + vec4<f32>(0.0, 1.0, 2.0, 3.0);
    return select(vec4<f32>(0.0), weights, (taps >= vec4<f32>(0.0)) & (taps < vec4<f32>(size)));
}

// The Mitchell cubic of level zero in nine fetches (`cubic_places`). A fetch between
// a decal's last texel and one past it reads the last alone, as the sampler clamps.
fn bicubicImage(uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(img_tex, 0));
    let position = uv * size - vec2<f32>(0.5);
    let cell = floor(position);
    let t = position - cell;
    let wx = mitchell_weights(t.x, MITCHELL_B, MITCHELL_C);
    let wy = mitchell_weights(t.y, MITCHELL_B, MITCHELL_C);
    let at_x = cubic_places(cell.x, wx) / size.x;
    let at_y = cubic_places(cell.y, wy) / size.y;
    let weight_x = cubic_fetch_weights(cubicWeights(wx, cell.x - 1.0, size.x, img_u.flags.x));
    let weight_y = cubic_fetch_weights(cubicWeights(wy, cell.y - 1.0, size.y, img_u.flags.y));
    var sum = vec4<f32>(0.0);
    var span = unit_span();
    for (var row = 0; row < 3; row = row + 1) {
        for (var column = 0; column < 3; column = column + 1) {
            let texel = interpolatedLevel(vec2<f32>(at_x[column], at_y[row]), size, 0);
            sum = sum + texel * (weight_x[column] * weight_y[row]);
            span = span_with(span, texel);
        }
    }
    return clamp_to_span(sum, span);
}

// The points a pixel reads and the level they read: `count` of them, `step` apart
// about the pixel's own, and `share` of the level after.
struct Footprint {
    first: vec2<f32>,
    step: vec2<f32>,
    count: u32,
    level: i32,
    share: f32,
}

// The footprint of a pixel whose steps across and down are `dpx_dx` and `dpx_dy`
// pixels of the image: up to four points along the longer one, so that a stretched
// image is averaged along the axis it is compressed on alone.
fn footprintOf(
    uv: vec2<f32>,
    dpx_dx: vec2<f32>,
    dpx_dy: vec2<f32>,
    img_size: vec2<f32>,
    levels: u32,
) -> Footprint {
    let across = length(dpx_dx);
    let down = length(dpx_dy);
    let longer = max(across, down);
    if (levels <= 1u || longer <= 1.0) {
        return Footprint(uv, vec2<f32>(0.0), 1u, 0, 0.0);
    }
    let shorter = max(min(across, down), 1e-6);
    let count = clamp(ceil(longer / shorter - 0.05), 1.0, 4.0);
    let lod = clamp(log2(longer / count), 0.0, f32(levels - 1u));
    let step = select(dpx_dy, dpx_dx, across >= down) / img_size / count;
    let first = uv - step * (0.5 * (count - 1.0));
    return Footprint(first, step, u32(count), i32(lod), fract(lod));
}

fn readPoint(uv: vec2<f32>, read: Footprint) -> vec4<f32> {
    let color = readLevel(uv, read.level);
    if (read.share == 0.0) {
        return color;
    }
    return mix(color, readLevel(uv, read.level + 1), read.share);
}

fn averagedImage(read: Footprint) -> vec4<f32> {
    if (read.count == 1u) {
        return readPoint(read.first, read);
    }
    var sum = vec4<f32>(0.0);
    for (var point = 0u; point < read.count; point = point + 1u) {
        sum = sum + readPoint(read.first + f32(point) * read.step, read);
    }
    return sum / f32(read.count);
}

// The share of the colour `readPoint` read at `uv` that lies inside a decal.
fn pointShare(uv: vec2<f32>, read: Footprint) -> f32 {
    let size = vec2<f32>(textureDimensions(img_tex, read.level));
    let share = decalShare(uv * size, size);
    if (read.share == 0.0) {
        return share;
    }
    let next = vec2<f32>(textureDimensions(img_tex, read.level + 1));
    return mix(share, decalShare(uv * next, next), read.share);
}

// The premultiplied `color` as the window shows the image's range, its gain map tiled as
// the image and averaged over the points that gave the colour, each by its share inside a
// decal.
fn rangedImage(color: vec4<f32>, read: Footprint, headroom: f32) -> vec4<f32> {
    let range = image_range();
    let weight = image_gain_weight(range, headroom);
    var map = vec4<f32>(0.0);
    if (weight > 0.0) {
        let size = vec2<f32>(textureDimensions(img_tex, 0)) * exp2(-(f32(read.level) + read.share));
        let lod = image_gain_map_lod(size);
        var shares = 0.0;
        for (var point = 0u; point < read.count; point = point + 1u) {
            let at = read.first + f32(point) * read.step;
            // Never zero: the cubic reaches further past an edge than this share does.
            let share = pointShare(at, read) + 1e-4;
            map = map + textureSampleLevel(image_gain_map, img_sampler, at, lod) * share;
            shares = shares + share;
        }
        map = map / shares;
    }
    return image_shown(range, color, map, weight, headroom);
}

// What a pixel of the fill is, at the fill's opacity.
fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let centered_pos = in.local_pos - img_u.bounds.zw * 0.5;
    let canvas_pt = sampledPoint(in) + img_u.bounds.xy;
    let img_px = vec2<f32>(
        img_u.inv_row0.x * canvas_pt.x + img_u.inv_row0.y * canvas_pt.y + img_u.inv_row0.z,
        img_u.inv_row1.x * canvas_pt.x + img_u.inv_row1.y * canvas_pt.y + img_u.inv_row1.z,
    );
    // wgsl-uniformity: the derivatives are taken before `clipAlpha`,
    // which branches on the fragment and may `discard`, before the box's field,
    // which branches per fragment, and before any branch below. They are of the
    // image's pixel before it is tiled, so a repeat's wrap is no step in them.
    let box_derivatives = screenDerivatives(centered_pos);
    let dpx_dx = dpdx(img_px);
    let dpx_dy = dpdy(img_px);
    let clip_alpha = clipAlpha(in.clip_position.xy, in.world_pos, img_u.clip);
    let bits = img_u.flags.w;
    let coverage = clip_alpha * shapeCoverage(in, centered_pos, box_derivatives);

    let img_size = max(img_u.image_meta.xy, vec2<f32>(1.0));
    let uv = img_px / img_size;
    let read = footprintOf(uv, dpx_dx, dpx_dy, img_size, (bits >> MIP_LEVELS_SHIFT) & 255u);
    var color: vec4<f32>;
    if ((bits & FLAG_NEAREST) != 0u) {
        color = nearestImage(uv);
    } else if ((bits & FLAG_BICUBIC) != 0u && magnifies_for_cubic(dpx_dx, dpx_dy)) {
        color = bicubicImage(uv);
    } else {
        color = averagedImage(read);
    }
    if ((bits & FLAG_RANGED) != 0u) {
        color = rangedImage(color, read, in.headroom);
    }
    color = withVertexColor(in, color);
    var shaded: ShadedFragment;
    shaded.color = color * img_u.image_meta.z;
    shaded.coverage = coverage;
    return shaded;
}
