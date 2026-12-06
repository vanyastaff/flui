// resample.wgsl
//
// Resamples a premultiplied RGBA source through an affine map: the output
// pixel whose centre is `p` (in output texels) shows the source at
// `map · p`, in source texels, read through the bound sampler (nearest or
// bilinear). A point outside `decal` reads transparent black; between
// `decal` and the texture edge the sampler clamps.
//
// ## Bind-group layout (group 0)
//
// | Binding | Stage | Type               | Content                        |
// |---------|-------|--------------------|--------------------------------|
// | 0       | FS    | Uniform buffer     | `ResampleUniforms` (64 bytes)  |
// | 1       | FS    | 2D float texture   | Source (premultiplied RGBA)    |
// | 2       | FS    | Filtering sampler  | Nearest or linear, clamped     |
//
// ## Uniform layout (`ResampleUniforms`, 64 bytes)
//
// | Byte offset | Size | Field       | Semantics                                      |
// |-------------|------|-------------|------------------------------------------------|
// | 0           | 16   | map_x       | `[xx, xy, x0, mode]`: `mode = 1` selects cubic |
// | 16          | 16   | map_y       | `[yx, yy, y0, 0]`: source y of `p`             |
// | 32          | 16   | decal       | Source texels read, `[l, t, r, b]`             |
// | 48          | 8    | source_size | Source texture size in texels                  |
// | 56          | 8    | cubic_bc    | Mitchell-Netravali `[b, c]` parameters         |

struct ResampleUniforms {
    /// Source x of output point `p` is `dot(map_x.xy, p) + map_x.z`; `map_x.w` is `1.0` for cubic.
    map_x: vec4<f32>,
    /// Source y of output point `p` is `dot(map_y.xy, p) + map_y.z`.
    map_y: vec4<f32>,
    /// The source texels a sample may read, `[left, top, right, bottom]`:
    /// a point outside them reads transparent black.
    decal: vec4<f32>,
    /// Source texture size in texels, to turn a texel position into UV.
    source_size: vec2<f32>,
    /// Mitchell-Netravali `[b, c]` weights when `map_x.w > 0.5`.
    cubic_bc: vec2<f32>,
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
    let source = vec2<f32>(
        dot(u.map_x.xy, p) + u.map_x.z,
        dot(u.map_y.xy, p) + u.map_y.z,
    );
    let inside = all(source >= u.decal.xy) && all(source <= u.decal.zw);
    if (u.map_x.w > 0.5) {
        if (!inside) {
            return vec4<f32>(0.0);
        }
        let dims = vec2<i32>(textureDimensions(src_texture));
        let max_coord = max(dims - vec2<i32>(1), vec2<i32>(0));
        let coord = source - vec2<f32>(0.5);
        let fl = floor(coord);
        let base = vec2<i32>(fl);
        let frac_uv = coord - fl;
        let wx = mitchell_weights(frac_uv.x, u.cubic_bc.x, u.cubic_bc.y);
        let wy = mitchell_weights(frac_uv.y, u.cubic_bc.x, u.cubic_bc.y);

        var acc = vec4<f32>(0.0);
        for (var j = 0; j < 4; j = j + 1) {
            let cy = clamp(base.y + j - 1, 0, max_coord.y);
            var row = vec4<f32>(0.0);
            for (var i = 0; i < 4; i = i + 1) {
                let cx = clamp(base.x + i - 1, 0, max_coord.x);
                row = row + textureLoad(src_texture, vec2<i32>(cx, cy), 0) * wx[i];
            }
            acc = acc + row * wy[j];
        }
        let alpha = max(acc.a, 0.0);
        let rgb = clamp(acc.rgb, vec3<f32>(0.0), vec3<f32>(max(alpha, 1.0)));
        return vec4<f32>(min(rgb, vec3<f32>(alpha)), alpha);
    }

    let texel = textureSampleLevel(src_texture, src_sampler, source / u.source_size, 0.0);
    return select(vec4<f32>(0.0), texel, inside);
}
