// resample.wgsl
//
// Resamples a premultiplied RGBA source through an affine or projective map:
// the output pixel whose centre is `p` (in output texels) shows the source at
// `(X, Y) / Z` with `(X, Y, Z) = map · (p, 1)`, in source texels, read either
// through the bound hardware sampler (nearest or bilinear) or through a
// separable 16-tap Mitchell-Netravali bicubic filter. A point outside `decal`,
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
// | 2       | FS    | Filtering sampler  | Nearest or linear, clamped     |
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
// | 56          | 4    | mode        | `0u` = hardware sampler, `1u` = 16-tap cubic   |
// | 60          | 4    | pad         | Explicit alignment padding                     |
// | 64          | 16   | projective  | `[zx, zy, z0]` the map's Z row, then `w_min`   |

const RESAMPLE_MODE_SAMPLER: u32 = 0u;
const RESAMPLE_MODE_CUBIC: u32 = 1u;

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
    /// `RESAMPLE_MODE_SAMPLER` (`0u`) or `RESAMPLE_MODE_CUBIC` (`1u`).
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

// Full-viewport quad: 6 vertices from vertex_index, two CCW triangles.
@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let xs = array<f32,6>(-1.0,  1.0, -1.0,  1.0,  1.0, -1.0);
    let ys = array<f32,6>(-1.0, -1.0,  1.0, -1.0,  1.0,  1.0);
    var out: VertexOutput;
    out.position = vec4<f32>(xs[vi], ys[vi], 0.0, 1.0);
    return out;
}

fn mitchell_weights(t: f32, b: f32, c: f32) -> vec4<f32> {
    let t2 = t * t;
    let t3 = t2 * t;

    let p0 = (12.0 - 9.0 * b - 6.0 * c);
    let p2 = (-18.0 + 12.0 * b + 6.0 * c);
    let p3 = (6.0 - 2.0 * b);

    let q0 = (-b - 6.0 * c);
    let q1 = (6.0 * b + 30.0 * c);
    let q2 = (-12.0 * b - 48.0 * c);
    let q3 = (8.0 * b + 24.0 * c);

    // Distances for offsets (-1, 0, 1, 2) are (1 + t, t, 1 - t, 2 - t).
    let d0 = 1.0 + t;
    let w0 = (q0 * d0 * d0 * d0 + q1 * d0 * d0 + q2 * d0 + q3) * (1.0 / 6.0);
    let w1 = (p0 * t3 + p2 * t2 + p3) * (1.0 / 6.0);
    let d2 = 1.0 - t;
    let w2 = (p0 * d2 * d2 * d2 + p2 * d2 * d2 + p3) * (1.0 / 6.0);
    let d3 = 2.0 - t;
    let w3 = (q0 * d3 * d3 * d3 + q1 * d3 * d3 + q2 * d3 + q3) * (1.0 / 6.0);
    return vec4<f32>(w0, w1, w2, w3);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // The fragment position is the output pixel's centre, in output texels.
    let p = in.position.xy;
    let z = dot(u.projective.xy, p) + u.projective.z;
    // In front of the camera plane by at least `w_min`: `0 < z <= 1 / w_min`.
    let front = z > 0.0 && z * u.projective.w <= 1.0;
    let source = vec2<f32>(
        dot(u.linear.xy, p) + u.translate.x,
        dot(u.linear.zw, p) + u.translate.y,
    ) / select(1.0, z, front);
    let inside = front && all(source >= u.decal.xy) && all(source <= u.decal.zw);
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
        for (var j = 0; j < 4; j = j + 1) {
            let ty = base.y + j - 1;
            var row = vec4<f32>(0.0);
            if (ty >= 0 && ty < dims.y) {
                for (var i = 0; i < 4; i = i + 1) {
                    let tx = base.x + i - 1;
                    if (tx >= 0 && tx < dims.x) {
                        row = row + textureLoad(src_texture, vec2<i32>(tx, ty), 0) * wx[i];
                    }
                }
            }
            acc = acc + row * wy[j];
        }
        let alpha = clamp(acc.a, 0.0, 1.0);
        let rgb = clamp(acc.rgb, vec3<f32>(0.0), vec3<f32>(alpha));
        return vec4<f32>(rgb, alpha);
    }

    let texel = textureSampleLevel(src_texture, src_sampler, source / u.source_size, 0.0);
    return select(vec4<f32>(0.0), texel, inside);
}
