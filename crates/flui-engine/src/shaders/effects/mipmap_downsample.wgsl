// One level of an image's mip chain: the texels of the level before it averaged over each new one,
// into `Rgba8Unorm`, `R8Unorm` or `Rgba16Float` (for an image wider than sRGB, ADR-0470 §3).
//
// `fs_plain` averages each channel by itself, which is the mean of premultiplied or opaque
// texels and of a gain map's channels. `fs_straight` is for texels that are not multiplied by
// their alpha: it weighs each colour by it and divides the sum by the summed alpha, since
// averaged apart from its alpha the colour of a transparent texel would darken its neighbours
// (`[1, 1, 1, 1]` and `[0, 0, 0, 0]` to `[0.5, 0.5, 0.5, 0.5]`, a quarter of the light).
// Neither clamps: an `Rgba8Unorm` level saturates at its store, and an `Rgba16Float` one keeps
// the extended range its source holds.

// A texel of the next level is the mean of the texels it covers, each weighed by the part of it
// that it covers: two along an even side, and along a side of `2m + 1`, whose next level has `m`,
// the whole of one and parts of its two neighbours. `TexelWindow::halved` follows the same reach.
//
// A texture in whole cells repeats the image's last column and row past its end (ADR-0501 §2).
// The repeats weigh nothing here, or a line along the edge would grow with each level. A texel
// that covers repeats alone is again a repeat of the last one that covers a part of the image.

@group(0) @binding(0)
var source_texture: texture_2d<f32>;

// Linear, clamped.
@group(0) @binding(1)
var source_sampler: sampler;

struct Level {
    @builtin(position) position: vec4<f32>,
    // How many texels of the source level the repeats take at the end of each side.
    @location(0) @interpolate(flat) repeats: vec2<f32>,
    // The least alpha of a texel that is there, below zero for no cutoff.
    @location(1) @interpolate(flat) cutoff: f32,
}

// Fullscreen oversized CCW triangle synthesized from the low two bits of `vertex_index`. The bits
// above are `repeats` in steps of 1/256 texel, twelve for each axis (`packed_repeats` in mipmap.rs).
// The one instance is the cutoff of a cut-out, in steps of 1/255, or zero for none.
@vertex
fn vs_main(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) cutoff: u32,
) -> Level {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    let repeats = vec2<u32>(vertex_index >> 2u, vertex_index >> 14u) & vec2<u32>(0xfffu);
    return Level(
        vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0),
        vec2<f32>(repeats) / 256.0,
        // Half a step below: eight bits compare as they do in the image.
        (f32(cutoff) - 0.5) / 255.0,
    );
}

// What texel `at` of the next level takes along one axis: the texels `first`, `first + 1` and
// `first + 2` of the source by `shares`, whose sum is one.
struct Reach {
    first: i32,
    shares: vec3<f32>,
}

fn reach(at: i32, size: i32, repeats: f32) -> Reach {
    if (size == 1) {
        return Reach(0, vec3<f32>(1.0, 0.0, 0.0));
    }
    let next = size / 2;
    let is_even = (size & 1) == 0;
    // Where the image ends, in texels of the source and of the next level.
    let end = f32(size) - repeats;
    let next_end = select(end * f32(next) / f32(size), end * 0.5, is_even);
    let held = min(at, i32(ceil(next_end)) - 1);
    var shares = vec3<f32>(0.5, 0.5, 0.0);
    if (!is_even) {
        shares = vec3<f32>(f32(next - held), f32(next), f32(held + 1)) / f32(size);
    }
    if (repeats > 0.0) {
        let places = vec3<f32>(vec3<i32>(0, 1, 2) + 2 * held);
        shares = shares * clamp(vec3<f32>(end) - places, vec3<f32>(0.0), vec3<f32>(1.0));
        shares = shares / (shares.x + shares.y + shares.z);
    }
    return Reach(2 * held, shares);
}

fn texel(at: vec2<i32>, straight: bool) -> vec4<f32> {
    let read = textureLoad(source_texture, at, 0);
    if (straight) {
        return vec4<f32>(read.rgb * read.a, read.a);
    }
    return read;
}

fn row_mean(at: vec2<i32>, across: vec3<f32>, straight: bool) -> vec4<f32> {
    var sum = texel(at, straight) * across.x;
    if (across.y > 0.0) {
        sum = sum + texel(at + vec2<i32>(1, 0), straight) * across.y;
    }
    if (across.z > 0.0) {
        sum = sum + texel(at + vec2<i32>(2, 0), straight) * across.z;
    }
    return sum;
}

// Whether the texel at `at` is the mean of four whole texels of the image: any but those of an
// odd side, and those partly or wholly past the image.
fn takes_four_alike(at: vec2<i32>, size: vec2<i32>, repeats: vec2<f32>) -> bool {
    let is_even = all((size & vec2<i32>(1)) == vec2<i32>(0));
    return is_even && all(vec2<f32>(2 * at + vec2<i32>(2)) <= vec2<f32>(size) - repeats);
}

fn mean(level: Level, straight: bool) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(source_texture, 0));
    let at = vec2<i32>(level.position.xy);
    if (takes_four_alike(at, size, level.repeats)) {
        if (!straight) {
            // One read between the four.
            let between = vec2<f32>(2 * at + vec2<i32>(1)) / vec2<f32>(size);
            return textureSampleLevel(source_texture, source_sampler, between, 0.0);
        }
        let first = 2 * at;
        return (texel(first, true) + texel(first + vec2<i32>(1, 0), true)
            + texel(first + vec2<i32>(0, 1), true) + texel(first + vec2<i32>(1, 1), true)) * 0.25;
    }
    let across = reach(at.x, size.x, level.repeats.x);
    let down = reach(at.y, size.y, level.repeats.y);
    let first = vec2<i32>(across.first, down.first);
    var sum = row_mean(first, across.shares, straight) * down.shares.x;
    if (down.shares.y > 0.0) {
        sum = sum + row_mean(first + vec2<i32>(0, 1), across.shares, straight) * down.shares.y;
    }
    if (down.shares.z > 0.0) {
        sum = sum + row_mean(first + vec2<i32>(0, 2), across.shares, straight) * down.shares.z;
    }
    return sum;
}

@fragment
fn fs_plain(level: Level) -> @location(0) vec4<f32> {
    return mean(level, false);
}

@fragment
fn fs_straight(level: Level) -> @location(0) vec4<f32> {
    let sum = mean(level, true);
    let rgb = select(vec3<f32>(0.0), sum.rgb / sum.a, sum.a > 0.0);
    return vec4<f32>(rgb, sum.a);
}

// A level of a cut-out (ADR-0585). The first holds how much of each texel is there, of a cut-out
// whose cutoff is `level.cutoff`, and the colours that are there multiplied by it; the levels after
// it, drawn with no cutoff, the mean of that.
fn covered(level: Level, straight: bool) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(source_texture, 0));
    let at = vec2<i32>(level.position.xy);
    let across = reach(at.x, size.x, level.repeats.x);
    let down = reach(at.y, size.y, level.repeats.y);
    var sum = vec4<f32>(0.0);
    for (var row = 0; row < 3; row = row + 1) {
        for (var column = 0; column < 3; column = column + 1) {
            let share = across.shares[column] * down.shares[row];
            if (share > 0.0) {
                let read = textureLoad(source_texture, vec2<i32>(across.first + column, down.first + row), 0);
                if (level.cutoff < 0.0) {
                    sum = sum + read * share;
                } else if (read.a >= level.cutoff) {
                    let colour = select(read.rgb / read.a, read.rgb, straight);
                    sum = sum + vec4<f32>(colour, 1.0) * share;
                }
            }
        }
    }
    return sum;
}

@fragment
fn fs_covered(level: Level) -> @location(0) vec4<f32> {
    return covered(level, false);
}

@fragment
fn fs_straight_covered(level: Level) -> @location(0) vec4<f32> {
    return covered(level, true);
}
