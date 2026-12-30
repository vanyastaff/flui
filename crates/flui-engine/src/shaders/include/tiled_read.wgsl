// The read of an image the sampler tiles, from a texture of its own: the image shader
// (`image_shader.wgsl`) and a program's `flui_image` (`fragment_program_host.wgsl`) are one
// picture by it (ADR-0501 §6, ADR-0564 §2).
//
// Needs `include/nearest.wgsl`, `cubic.wgsl` and `include/cubic_fetch.wgsl` beside it. No
// function takes a derivative, so each may be called in any control flow.

// `FilterQuality::None`: the nearest texel, by the sampler.
const TILED_NEAREST: u32 = 1u;
// `FilterQuality::High`: the Mitchell cubic of level zero where the read magnifies along both axes.
const TILED_BICUBIC: u32 = 4u;
// The texels are not multiplied by their alpha, so the shader weighs them in the sampler's place.
const TILED_STRAIGHT: u32 = 8u;
const TILED_LEVELS_SHIFT: u32 = 16u;
// The tile mode that is no address mode: the sampler clamps, and what lies past the edge is taken
// away.
const TILE_DECAL: u32 = 3u;

struct TiledImage {
    // `[tile_x, tile_y]`.
    tiles: vec2<u32>,
    // The `TILED_*` bits, and in bits 16 to 23 how many levels of the chain are read
    // (`FilterQuality::Medium` and `High`), `0` or `1` for level zero alone. The host counts
    // them: GLSL ES 3.0 and WebGL2 have no query for them (`textureNumLevels`).
    bits: u32,
}

// The share of a bilinear read at `position` of a level of `size` texels that falls inside a decal
// image: the texels past its edge are transparent.
fn decalShare(image: TiledImage, position: vec2<f32>, size: vec2<f32>) -> f32 {
    let inside = clamp(position + 0.5, vec2<f32>(0.0), vec2<f32>(1.0))
        * clamp(size - position + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    let decal = image.tiles == vec2<u32>(TILE_DECAL);
    let share = select(vec2<f32>(1.0), inside, decal);
    return share.x * share.y;
}

fn premultipliedTexel(tex: texture_2d<f32>, samp: sampler, centre: vec2<f32>, level: i32) -> vec4<f32> {
    let straight = textureSampleLevel(tex, samp, centre, f32(level));
    return vec4<f32>(straight.rgb * straight.a, straight.a);
}

// What the sampler reads of premultiplied texels, of straight ones: each is multiplied by its alpha
// before it is weighed. The sampler still tiles them: read at its centre, a texel is weighed alone.
fn weighedLevel(tex: texture_2d<f32>, samp: sampler, position: vec2<f32>, size: vec2<f32>, level: i32) -> vec4<f32> {
    let corner = floor(position - vec2<f32>(0.5));
    let t = position - vec2<f32>(0.5) - corner;
    let first = (corner + vec2<f32>(0.5)) / size;
    let next = (corner + vec2<f32>(1.5)) / size;
    let top = mix(
        premultipliedTexel(tex, samp, first, level),
        premultipliedTexel(tex, samp, vec2<f32>(next.x, first.y), level),
        t.x,
    );
    let bottom = mix(
        premultipliedTexel(tex, samp, vec2<f32>(first.x, next.y), level),
        premultipliedTexel(tex, samp, next, level),
        t.x,
    );
    return mix(top, bottom, t.y);
}

// The premultiplied colour of a level interpolated at `uv`, a decal's edge left to the caller.
fn interpolatedLevel(tex: texture_2d<f32>, samp: sampler, image: TiledImage, uv: vec2<f32>, size: vec2<f32>, level: i32) -> vec4<f32> {
    if ((image.bits & TILED_STRAIGHT) != 0u) {
        return weighedLevel(tex, samp, uv * size, size, level);
    }
    return textureSampleLevel(tex, samp, uv, f32(level));
}

fn readLevel(tex: texture_2d<f32>, samp: sampler, image: TiledImage, uv: vec2<f32>, level: i32) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(tex, level));
    return interpolatedLevel(tex, samp, image, uv, size, level) * decalShare(image, uv * size, size);
}

// The texel `uv` falls in, as the texture holds it: `samp` is the nearest one, and tiles.
fn nearestTexel(tex: texture_2d<f32>, samp: sampler, image: TiledImage, uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(tex, 0));
    let texel = nearestTexelAt(uv * size);
    // A place that is no number is inside of nothing, as one past the edge.
    let inside = (texel >= vec2<f32>(0.0)) & (texel < size);
    if (any(!inside & (image.tiles == vec2<u32>(TILE_DECAL)))) {
        return vec4<f32>(0.0);
    }
    return textureSampleLevel(tex, samp, (texel + vec2<f32>(0.5)) / size, 0.0);
}

// The weights of the taps of an axis of a cubic, those of a decal's texels past its edge gone.
fn cubicWeights(weights: vec4<f32>, first: f32, size: f32, tile: u32) -> vec4<f32> {
    if (tile != TILE_DECAL) {
        return weights;
    }
    let taps = first + vec4<f32>(0.0, 1.0, 2.0, 3.0);
    return select(vec4<f32>(0.0), weights, (taps >= vec4<f32>(0.0)) & (taps < vec4<f32>(size)));
}

// The Mitchell cubic of level zero in nine fetches (`cubic_places`). A fetch between a decal's last
// texel and one past it reads the last alone, as the sampler clamps.
fn bicubicImage(tex: texture_2d<f32>, samp: sampler, image: TiledImage, uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(tex, 0));
    let position = uv * size - vec2<f32>(0.5);
    let cell = floor(position);
    let t = position - cell;
    let wx = mitchell_weights(t.x, MITCHELL_B, MITCHELL_C);
    let wy = mitchell_weights(t.y, MITCHELL_B, MITCHELL_C);
    let at_x = cubic_places(cell.x, wx) / size.x;
    let at_y = cubic_places(cell.y, wy) / size.y;
    let weight_x = cubic_fetch_weights(cubicWeights(wx, cell.x - 1.0, size.x, image.tiles.x));
    let weight_y = cubic_fetch_weights(cubicWeights(wy, cell.y - 1.0, size.y, image.tiles.y));
    var sum = vec4<f32>(0.0);
    var span = unit_span();
    for (var row = 0; row < 3; row = row + 1) {
        for (var column = 0; column < 3; column = column + 1) {
            let texel = interpolatedLevel(tex, samp, image, vec2<f32>(at_x[column], at_y[row]), size, 0);
            sum = sum + texel * (weight_x[column] * weight_y[row]);
            span = span_with(span, texel);
        }
    }
    return clamp_to_span(sum, span);
}

// How a pixel reads the image: `count` points, `step` apart from `first` on, each at `level` and
// `share` of the level after, or the cubic where it magnifies.
struct Footprint {
    first: vec2<f32>,
    step: vec2<f32>,
    count: u32,
    level: i32,
    share: f32,
    is_cubic: bool,
}

// Whether both parts of `step` are numbers and shorter than 1e9. Read from their bits: a driver's
// compiler may assume that a float is a number, and then a comparison lets one that is not through.
fn isBoundedStep(step: vec2<f32>) -> bool {
    return all((bitcast<vec2<u32>>(step) & vec2<u32>(0x7fffffffu)) < bitcast<vec2<u32>>(vec2<f32>(1e9)));
}

// The footprint at `uv` of an image of `img_size` pixels, `dpx_dx` and `dpx_dy` of which a pixel
// steps across and down: up to four points along the longer step, so that a stretched image is
// averaged along the axis it is compressed on alone. Steps no image is as long as, which a program
// may name, read level zero, as those that are not finite do.
fn footprintOf(
    image: TiledImage,
    uv: vec2<f32>,
    dpx_dx: vec2<f32>,
    dpx_dy: vec2<f32>,
    img_size: vec2<f32>,
) -> Footprint {
    let levels = (image.bits >> TILED_LEVELS_SHIFT) & 255u;
    let across = length(dpx_dx);
    let down = length(dpx_dy);
    let longer = max(across, down);
    let is_bounded = isBoundedStep(dpx_dx) && isBoundedStep(dpx_dy);
    let is_cubic = (image.bits & TILED_BICUBIC) != 0u && is_bounded && magnifies_for_cubic(dpx_dx, dpx_dy);
    if (levels <= 1u || !is_bounded || longer <= 1.0) {
        return Footprint(uv, vec2<f32>(0.0), 1u, 0, 0.0, is_cubic);
    }
    let shorter = max(min(across, down), 1e-6);
    let count = clamp(ceil(longer / shorter - 0.05), 1.0, 4.0);
    let lod = clamp(log2(longer / count), 0.0, f32(levels - 1u));
    let step = select(dpx_dy, dpx_dx, across >= down) / img_size / count;
    let first = uv - step * (0.5 * (count - 1.0));
    return Footprint(first, step, u32(count), i32(lod), fract(lod), is_cubic);
}

fn readPoint(tex: texture_2d<f32>, samp: sampler, image: TiledImage, uv: vec2<f32>, read: Footprint) -> vec4<f32> {
    let color = readLevel(tex, samp, image, uv, read.level);
    if (read.share == 0.0) {
        return color;
    }
    return mix(color, readLevel(tex, samp, image, uv, read.level + 1), read.share);
}

fn averagedImage(tex: texture_2d<f32>, samp: sampler, image: TiledImage, read: Footprint) -> vec4<f32> {
    if (read.count == 1u) {
        return readPoint(tex, samp, image, read.first, read);
    }
    var sum = vec4<f32>(0.0);
    for (var point = 0u; point < read.count; point = point + 1u) {
        sum = sum + readPoint(tex, samp, image, read.first + f32(point) * read.step, read);
    }
    return sum / f32(read.count);
}

// The premultiplied colour of a filtered read, by the footprint `read` of `uv`.
fn filteredImage(tex: texture_2d<f32>, samp: sampler, image: TiledImage, uv: vec2<f32>, read: Footprint) -> vec4<f32> {
    if (read.is_cubic) {
        return bicubicImage(tex, samp, image, uv);
    }
    return averagedImage(tex, samp, image, read);
}
