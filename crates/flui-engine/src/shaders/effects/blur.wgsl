// blur.wgsl
//
// The three passes of a Gaussian blur (ADR-0506): `fs_halve` averages its
// source down to half the size along each axis `u.scale` doubles, `fs_gauss`
// weighs a row, a column or an oblique line (ADR-0447 §5), and `fs_double`
// enlarges by one bilinear read. Every read is bilinear, so along an axis one
// fetch weighs two texels; along a line each fetch is one place.
//
// The first pass of a blur addresses the tile mode past `u.content`. What it
// writes holds the extension, so a later pass reads it clamped to its edge: by
// the sampler alone, with `u.interior` over everything, where a texture holds
// that and no more, and by `u.content` where it is a tile of one.
//
// Premultiplied-direct, sRGB-encoded (or linear float when bound to an
// `Rgba16Float` working target).

const DECAL: u32 = 0u;
const CLAMP: u32 = 1u;
const REPEAT: u32 = 2u;

// `NEAR_TAPS` and `ALL_TAPS` of `record::blur_plan`.
const NEAR_TAPS: i32 = 3;
const ALL_TAPS: i32 = 5;

// Where a halving reads from the middle of the two texels it covers: the
// place between the texel it covers and the one past it that weighs them
// 3 to 1.
const HALVE_OFFSET: f32 = 0.75;

struct BlurUniforms {
    // A pixel at `position` lies at `position * scale + origin` of the source,
    // in its texels.
    scale: vec2<f32>,
    origin: vec2<f32>,
    // Where the source holds content, in its texels: left, top, right, bottom.
    content: vec4<f32>,
    // The positions from which no read reaches past the content.
    interior: vec4<f32>,
    // The size of a source texel in texture coordinates.
    texel: vec2<f32>,
    // A step of the Gaussian, in texels: along an axis, or along a line at most
    // one on either.
    direction: vec2<f32>,
    tile_mode: u32,
    // 1 when the kernel reaches past `NEAR_TAPS`.
    far: u32,
    // The weight of the Gaussian's middle texel.
    centre: f32,
    padding: f32,
    // The Gaussian's taps on one side: how far from the middle each reads and
    // what it weighs. The other side mirrors them.
    taps: array<vec4<f32>, 5>,
}

@group(0) @binding(0)
var<uniform> u: BlurUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

@group(0) @binding(2)
var src_sampler: sampler;

// Fullscreen oversized CCW triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

// The source interpolated at `at`, in texels.
fn read(at: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(src_texture, src_sampler, at * u.texel, 0.0);
}

// The source as the tile mode extends it past `u.content`, interpolated at
// `at`. Clamping and mirroring map the place between two texels to the place
// between the two they stand for, so both read once.
fn read_extended(at: vec2<f32>) -> vec4<f32> {
    let centre = 0.5 * (u.content.xy + u.content.zw);
    let first = min(u.content.xy + 0.5, centre);
    let last = max(u.content.zw - 0.5, centre);
    if u.tile_mode == CLAMP {
        return read(clamp(at, first, last));
    }
    if u.tile_mode == DECAL {
        // Of the two texels around `at` along each axis, those outside the
        // content weigh nothing.
        let near = floor(at - 0.5) + 0.5;
        let far = near + 1.0;
        let share = at - near;
        let near_weight = select(vec2<f32>(0.0), 1.0 - share, (near >= u.content.xy) & (near <= u.content.zw));
        let far_weight = select(vec2<f32>(0.0), share, (far >= u.content.xy) & (far <= u.content.zw));
        let weight = near_weight + far_weight;
        return read(near + far_weight / max(weight, vec2<f32>(1e-6))) * (weight.x * weight.y);
    }
    let period = max(u.content.zw - u.content.xy, vec2<f32>(1.0));
    let turns = (at - u.content.xy) / period;
    if u.tile_mode == REPEAT {
        let tiled = u.content.xy + (turns - floor(turns)) * period;
        // Across the seam the content's last texel lies beside its first.
        let past_last = tiled - last;
        let before_first = tiled - first + 1.0;
        let share = select(select(vec2<f32>(0.0), past_last, past_last > vec2<f32>(0.0)), before_first, tiled < first);
        let from_place = select(clamp(tiled, first, last), last, share > vec2<f32>(0.0));
        if all(share == vec2<f32>(0.0)) {
            return read(from_place);
        }
        let to_place = select(from_place, first, share > vec2<f32>(0.0));
        let top = mix(read(from_place), read(vec2<f32>(to_place.x, from_place.y)), share.x);
        let bottom = mix(read(vec2<f32>(from_place.x, to_place.y)), read(to_place), share.x);
        return mix(top, bottom, share.y);
    }
    let folded = 1.0 - abs(turns - 2.0 * floor(turns * 0.5) - 1.0);
    return read(clamp(u.content.xy + folded * period, first, last));
}

fn is_interior(at: vec2<f32>) -> bool {
    return all(at >= u.interior.xy) && all(at <= u.interior.zw);
}

@fragment
fn fs_halve(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy * u.scale + u.origin;
    let d = select(vec2<f32>(0.0), vec2<f32>(HALVE_OFFSET), u.scale > vec2<f32>(1.0));
    let e = vec2<f32>(d.x, -d.y);
    if is_interior(at) {
        return 0.25 * (read(at - d) + read(at + e) + read(at - e) + read(at + d));
    }
    return 0.25 * (read_extended(at - d) + read_extended(at + e) + read_extended(at - e) + read_extended(at + d));
}

@fragment
fn fs_gauss(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy * u.scale + u.origin;
    if is_interior(at) {
        var sum = read(at) * u.centre;
        for (var i = 0; i < NEAR_TAPS; i++) {
            let tap = u.taps[i];
            sum += (read(at - u.direction * tap.x) + read(at + u.direction * tap.x)) * tap.y;
        }
        if u.far != 0u {
            for (var i = NEAR_TAPS; i < ALL_TAPS; i++) {
                let tap = u.taps[i];
                sum += (read(at - u.direction * tap.x) + read(at + u.direction * tap.x)) * tap.y;
            }
        }
        return sum;
    }
    var sum = read_extended(at) * u.centre;
    for (var i = 0; i < NEAR_TAPS; i++) {
        let tap = u.taps[i];
        sum += (read_extended(at - u.direction * tap.x) + read_extended(at + u.direction * tap.x)) * tap.y;
    }
    if u.far != 0u {
        for (var i = NEAR_TAPS; i < ALL_TAPS; i++) {
            let tap = u.taps[i];
            sum += (read_extended(at - u.direction * tap.x) + read_extended(at + u.direction * tap.x)) * tap.y;
        }
    }
    return sum;
}

@fragment
fn fs_double(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return read(position.xy * u.scale + u.origin);
}
