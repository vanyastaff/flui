// resample.wgsl
//
// Resamples a premultiplied RGBA source through an affine or projective map:
// the output pixel whose centre is `p` (in output texels) shows the source at
// `(X, Y) / Z` with `(X, Y, Z) = map · (p, 1)`, in source texels, read as the texel it falls in,
// through the bilinear sampler, as the mean of bilinear samples
// across the output pixel (what a shrunk picture needs, ADR-0437 §2), or through a
// separable 16-tap Mitchell-Netravali bicubic filter, whose weights are those
// of `cubic.wgsl`, shared with the image draws. A point outside `decal`,
// or whose `Z` is not positive or whose camera depth `1 / Z` is below
// `projective.w` (at or behind the camera plane, ADR-0437), reads transparent
// black. An affine map has `Z = 1`, and its divide changes no bit.
//
// ## Bind-group layout (group 0)
//
// | Binding | Stage | Type               | Content                        |
// |---------|-------|--------------------|--------------------------------|
// | 0       | FS    | Uniform buffer     | `ResampleUniforms` (80 bytes)  |
// | 1       | FS    | 2D float texture   | Source (premultiplied RGBA)    |
// | 2       | FS    | Filtering sampler  | Linear, clamped                |
//
// ## Uniform layout (`ResampleUniforms`, 80 bytes)
//
// | Byte offset | Size | Field       | Semantics                                      |
// |-------------|------|-------------|------------------------------------------------|
// | 0           | 16   | linear      | `[xx, xy, yx, yy]` 2x2 of the map's X, Y rows  |
// | 16          | 8    | translate   | `[x0, y0]` translation in source texels        |
// | 24          | 8    | source_size | Source texture size in texels                  |
// | 32          | 16   | decal       | Source texels read, `[l, t, r, b]`             |
// | 48          | 8    | cubic_bc    | Mitchell-Netravali `[b, c]` parameters         |
// | 56          | 4    | mode        | A `RESAMPLE_MODE_*` below                       |
// | 60          | 4    | pad         | Explicit alignment padding                     |
// | 64          | 16   | projective  | `[zx, zy, z0]` the map's Z row, then `w_min`   |
import package::cubic::{mitchell_weights, unit_span, span_with, clamp_to_span};

const RESAMPLE_MODE_LINEAR: u32 = 0u;
const RESAMPLE_MODE_CUBIC: u32 = 1u;
const RESAMPLE_MODE_MEAN: u32 = 2u;
const RESAMPLE_MODE_NEAREST: u32 = 3u;

/// The most samples a pixel takes along one axis: where the source is shrunk more than this many
/// times, they stand further than a texel apart.
const MAX_SAMPLES: f32 = 16.0;
/// The samples each way of a pixel whose centre shows nothing but whose edge may.
const EDGE_SAMPLES: i32 = 4;

struct ResampleUniforms {
    /// `[xx, xy, yx, yy]` mapping output texel `p` to `(xx*p.x + xy*p.y, yx*p.x + yy*p.y)`.
    linear: vec4<f32>,
    /// `[x0, y0]` source translation in texels.
    translate: vec2<f32>,
    /// Source texture size in texels, to turn a texel position into UV.
    source_size: vec2<f32>,
    /// The source texels a sample may read, `[left, top, right, bottom]`:
    /// a point outside them reads transparent black.
    decal: vec4<f32>,
    /// Mitchell-Netravali `[b, c]` parameters when `mode == RESAMPLE_MODE_CUBIC`.
    cubic_bc: vec2<f32>,
    /// A `RESAMPLE_MODE_*`.
    mode: u32,
    pad: u32,
    /// `[zx, zy, z0, w_min]`: the map's third row, whose value at `p` is the
    /// reciprocal of the shown point's camera depth, and the least depth shown.
    /// An affine map passes `[0, 0, 1, w_min]`.
    projective: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> u: ResampleUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

@group(0) @binding(2)
var src_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
}

// Fullscreen oversized CCW triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    var out: VertexOutput;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return out;
}

/// What the map shows at an output point.
struct Shown {
    /// The shown point, in source texels.
    source: vec2<f32>,
    /// The reciprocal of its camera depth; 1 where nothing is in front of the camera.
    z: f32,
    /// Whether the point is in front of the camera.
    front: bool,
    /// Whether the source holds anything there.
    inside: bool,
}

fn shown_at(p: vec2<f32>) -> Shown {
    let z = dot(u.projective.xy, p) + u.projective.z;
    // In front of the camera plane by at least `w_min`: `0 < z <= 1 / w_min`.
    let front = z > 0.0 && z * u.projective.w <= 1.0;
    let divisor = select(1.0, z, front);
    let source = vec2<f32>(
        dot(u.linear.xy, p) + u.translate.x,
        dot(u.linear.zw, p) + u.translate.y,
    ) / divisor;
    let inside = front && all(source >= u.decal.xy) && all(source <= u.decal.zw);
    return Shown(source, divisor, front, inside);
}

/// How many samples a pixel takes along an axis on which it covers `texels` of the source: one
/// about every texel, and one alone up to a quarter more than a texel.
fn samples_over(texels: f32) -> i32 {
    return i32(clamp(ceil(texels - 0.25), 1.0, MAX_SAMPLES));
}

/// The mean of the source over the output pixel whose centre is `p`: a grid of bilinear samples,
/// each mapped and tested on its own. The grid is a pixel wide each way and turned to the
/// directions in which the map shrinks the most and the least, so it takes about as many samples as
/// the pixel covers texels, whichever way the plane recedes on the screen. Where the map does not
/// shrink the source the grid is the one sample at the centre.
fn mean_over_pixel(p: vec2<f32>) -> vec4<f32> {
    let centre = shown_at(p);
    // The grid's corners lie at most `reach` from the centre along each axis, and `z` is linear, so
    // over the grid it stays within `sway` of the centre's.
    let reach = 0.70711;
    let z = dot(u.projective.xy, p) + u.projective.z;
    let sway = reach * (abs(u.projective.x) + abs(u.projective.y));
    if (z + sway <= 0.0 || (z - sway) * u.projective.w > 1.0) {
        return vec4<f32>(0.0);
    }
    // A pixel the camera plane or the horizon crosses with its centre beyond it has no steps to
    // take the grid from: it shows the mean of a square one.
    var along_most = vec2<f32>(1.0, 0.0);
    var columns = EDGE_SAMPLES;
    var rows = EDGE_SAMPLES;
    if (centre.front) {
        // How far the shown point moves for one pixel along each axis.
        let across = (u.linear.xz - centre.source * u.projective.x) / centre.z;
        let down = (u.linear.yw - centre.source * u.projective.y) / centre.z;
        // Nothing the grid reaches is content. A point `q` from the centre shows what lies
        // `(across * q.x + down * q.y) * z / (z + projective.xy . q)` from what the centre shows.
        let nearest = clamp(centre.source, u.decal.xy, max(u.decal.xy, u.decal.zw));
        let past = abs(centre.source - nearest) * (z - sway);
        if (any(past > (abs(across) + abs(down)) * reach * z)) {
            return vec4<f32>(0.0);
        }
        // The singular values of the two steps, and the direction on the screen of the greater one.
        let sum = dot(across, across) + dot(down, down);
        let difference = dot(across, across) - dot(down, down);
        let shear = 2.0 * dot(across, down);
        let spread = length(vec2<f32>(difference, shear));
        let most = sqrt((sum + spread) * 0.5);
        let least = abs(across.x * down.y - across.y * down.x) / most;
        let angle = select(0.0, 0.5 * atan2(shear, difference), spread > sum * 1e-4);
        along_most = vec2<f32>(cos(angle), sin(angle));
        columns = samples_over(most);
        rows = samples_over(least);
    }
    let along_least = vec2<f32>(-along_most.y, along_most.x);
    let spacing = 1.0 / vec2<f32>(f32(columns), f32(rows));
    var total = vec4<f32>(0.0);
    for (var row = 0; row < rows; row = row + 1) {
        for (var column = 0; column < columns; column = column + 1) {
            let offset = (vec2<f32>(f32(column), f32(row)) + 0.5) * spacing - 0.5;
            let shown = shown_at(p + along_most * offset.x + along_least * offset.y);
            if (shown.inside) {
                let uv = shown.source / u.source_size;
                total = total + textureSampleLevel(src_texture, src_sampler, uv, 0.0);
            }
        }
    }
    return total * spacing.x * spacing.y;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // The fragment position is the output pixel's centre, in output texels.
    let p = in.position.xy;
    if (u.mode == RESAMPLE_MODE_MEAN) {
        return mean_over_pixel(p);
    }
    let centre = shown_at(p);
    let source = centre.source;
    let inside = centre.inside;
    if (u.mode == RESAMPLE_MODE_CUBIC) {
        if (!inside) {
            return vec4<f32>(0.0);
        }
        let dims = vec2<i32>(textureDimensions(src_texture));
        let coord = source - vec2<f32>(0.5);
        let fl = floor(coord);
        let base = vec2<i32>(fl);
        let frac_uv = coord - fl;
        let wx = mitchell_weights(frac_uv.x, u.cubic_bc.x, u.cubic_bc.y);
        let wy = mitchell_weights(frac_uv.y, u.cubic_bc.x, u.cubic_bc.y);

        var acc = vec4<f32>(0.0);
        var span = unit_span();
        for (var j = 0; j < 4; j = j + 1) {
            let ty = base.y + j - 1;
            var row = vec4<f32>(0.0);
            if (ty >= 0 && ty < dims.y) {
                for (var i = 0; i < 4; i = i + 1) {
                    let tx = base.x + i - 1;
                    if (tx >= 0 && tx < dims.x) {
                        let texel = textureLoad(src_texture, vec2<i32>(tx, ty), 0);
                        span = span_with(span, texel);
                        row = row + texel * wx[i];
                    }
                }
            }
            acc = acc + row * wy[j];
        }
        return clamp_to_span(acc, span);
    }

    // A move by half a pixel puts the centre of every pixel on the line between two texels, where one
    // card's sampler takes the first of them and another's the second. Here it is always the second.
    if (u.mode == RESAMPLE_MODE_NEAREST) {
        let last = vec2<i32>(textureDimensions(src_texture)) - 1;
        let texel = textureLoad(src_texture, clamp(vec2<i32>(floor(source)), vec2<i32>(0), last), 0);
        return select(vec4<f32>(0.0), texel, inside);
    }

    let texel = textureSampleLevel(src_texture, src_sampler, source / u.source_size, 0.0);
    return select(vec4<f32>(0.0), texel, inside);
}
