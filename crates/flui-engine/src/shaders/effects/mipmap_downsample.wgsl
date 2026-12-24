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

@group(0) @binding(0)
var source_texture: texture_2d<f32>;

// Fullscreen oversized CCW triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

// The shares of the texels `2 * at`, `2 * at + 1` and `2 * at + 2` of a side of `size` in texel
// `at` of the next level.
fn shares(at: i32, size: i32) -> vec3<f32> {
    if (size == 1) {
        return vec3<f32>(1.0, 0.0, 0.0);
    }
    if ((size & 1) == 0) {
        return vec3<f32>(0.5, 0.5, 0.0);
    }
    let next = size / 2;
    return vec3<f32>(f32(next - at), f32(next), f32(at + 1)) / f32(size);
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

fn mean(position: vec4<f32>, straight: bool) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(source_texture, 0));
    let at = vec2<i32>(position.xy);
    let across = shares(at.x, size.x);
    let down = shares(at.y, size.y);
    var sum = row_mean(2 * at, across, straight) * down.x;
    if (down.y > 0.0) {
        sum = sum + row_mean(2 * at + vec2<i32>(0, 1), across, straight) * down.y;
    }
    if (down.z > 0.0) {
        sum = sum + row_mean(2 * at + vec2<i32>(0, 2), across, straight) * down.z;
    }
    return sum;
}

@fragment
fn fs_plain(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return mean(position, false);
}

@fragment
fn fs_straight(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let sum = mean(position, true);
    let rgb = select(vec3<f32>(0.0), sum.rgb / sum.a, sum.a > 0.0);
    return vec4<f32>(rgb, sum.a);
}
