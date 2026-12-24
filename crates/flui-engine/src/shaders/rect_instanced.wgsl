// Instanced rectangle shader for FLUI (SDF-based, full-affine transform).
//
// Renders multiple rectangles in a single draw call using GPU instancing.
// Each instance carries: local bounds, color, corner radii, a full 2×3 affine
// (2×2 linear + translation), and an optional SDF clip rrect.
//
// ## Affine transform design
//
// The vertex shader applies a full 2×3 affine in LOCAL space, enabling correct
// SDF anti-aliasing for rotated and skewed rects without any fragment-shader
// change:
//
//   local_pos = vertex.position * bounds.zw + bounds.xy
//   M         = mat2x2(transform.xy, transform.zw)   // column-major 2×2
//   device    = M * local_pos + transform_translate.xy
//
// The SDF fragment evaluates distance in LOCAL space (via `uv` / `rect_size`);
// `bandCoverage` carries the local normal through `dpdx(p)`/`dpdy(p)`
// (`normalPixel`) to measure how fast that local distance moves per device
// pixel, yielding ~1-device-px AA
// under ANY affine (rotation/skew/anisotropic scale); L1/fwidth would
// overestimate diagonal edges by up to √2.
//
// For the baked-AABB fast path (axis-aligned SrcOver):
//   transform           = [1, 0, 0, 1]   (identity 2×2)
//   transform_translate = [0, 0, 0, 0]
//   device = identity * local + 0 = local  → byte-identical output.
//
// Antialiasing and clipping:
// - The edge is about one device pixel wide at any zoom and under rotation: coverage
//   comes from the L2 screen-space gradient of the local distance.
// - A box or a band thinner than one device pixel covers its area: it is drawn
//   one pixel wide and its coverage scaled (`subpixelShape`, `bandCoverage`).
// - A rounded-rect clip is evaluated here from the clip table, with no stencil buffer.

// Vertex input (shared unit quad: [0,0] to [1,1])
struct VertexInput {
    @location(0) position: vec2<f32>,  // Quad corner [0-1, 0-1]
}

// Instance input (per-rectangle data, 84 bytes)
struct InstanceInput {
    @location(2) bounds: vec4<f32>,              // [x_local, y_local, width_local, height_local]
    @location(3) color: vec4<f32>,               // [r, g, b, a] in 0-1 range
    @location(4) corner_radii: vec4<f32>,        // [tl, tr, br, bl]
    @location(5) transform: vec4<f32>,           // 2x2 linear affine col-major: [a, b, c, d]
    @location(6) transform_translate: vec2<f32>, // [tx, ty] translation part of affine
    @location(7) clip_id: u32,                   // index into @group(2) clip_table (0 = unclipped)
    @location(8) shape_flags: u32,               // RECT_FLAG_ALIASED | RECT_FLAG_SUPERELLIPSE
    @location(9) stroke_width: f32,              // concentric band width in local units (0 = fill)
}

// Vertex output / Fragment input
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) rect_size: vec2<f32>,
    @location(3) @interpolate(flat) corner_radii: vec4<f32>,
    @location(4) world_pos: vec2<f32>,
    @location(5) @interpolate(flat) clip_id: u32,
    @location(6) @interpolate(flat) shape_flags: u32,
    @location(7) @interpolate(flat) stroke_width: f32,
    @location(8) clip_place: vec2<f32>,
}

// Viewport uniform (for screen-space to clip-space conversion)
struct Viewport {
    size: vec2<f32>,      // Viewport size in pixels
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

// =============================================================================
// SDF Functions (inline for this shader, can be extracted to common library)
// =============================================================================

// =============================================================================
// Vertex Shader
// =============================================================================

@vertex
fn vs_main(
    vertex: VertexInput,
    instance: InstanceInput,
) -> VertexOutput {
    var out: VertexOutput;

    // Map unit quad [0,0]–[1,1] to local shape space, EXPANDED outward by a
    // ~1.5 device-px AA fringe.
    //
    // The SDF anti-aliases the edge over a ~1 device-px band that straddles the
    // geometric boundary (inside AND outside). A quad sized to the exact rect
    // only rasterizes fragments whose center is inside, so the OUTER half of the
    // AA band is never shaded — invisible for axis-aligned edges (outer fringe
    // pixels have dist > edge_width → alpha 0) but visibly truncating for
    // diagonal/rotated edges, where an outside-center pixel can still be ~50%
    // covered. Expanding the quad gives those fringe pixels fragments; the SDF
    // distance is still measured to the TRUE rect (via `out.uv` below), so the
    // shape is unchanged — only the outer fringe is added.
    //
    // Margin is applied in LOCAL units = fringe_device / per-axis scale, so the
    // fringe is ~1.5 device-px at any zoom/rotation. Column lengths of the 2×2
    // give the local→device scale per axis.
    let fringe_device = 1.5;
    let col0_len = length(instance.transform.xy); // |x-column| → device x-scale
    let col1_len = length(instance.transform.zw); // |y-column| → device y-scale
    let size_safe = max(instance.bounds.zw, vec2<f32>(1e-6, 1e-6));
    let margin_local = vec2<f32>(
        fringe_device / max(col0_len, 1e-6),
        fringe_device / max(col1_len, 1e-6),
    );
    // Expand the unit quad to [-e, 1+e] where e = margin_local / size.
    let expand = margin_local / size_safe;
    let exp_pos = vertex.position * (1.0 + 2.0 * expand) - expand;
    let local_pos = exp_pos * instance.bounds.zw + instance.bounds.xy;

    // Apply the full 2×3 affine: device = M * local + t.
    //
    // transform = [a, b, c, d] is the 2×2 linear part column-major:
    //   x-column = (a, b), y-column = (c, d).
    // So: M * p = (a*p.x + c*p.y,  b*p.x + d*p.y).
    //
    // For the baked-AABB path: M=identity ([1,0,0,1]), t=[0,0] →
    // device = local (byte-identical output).
    let m = mat2x2<f32>(
        instance.transform.xy,  // x-column (a, b)
        instance.transform.zw,  // y-column (c, d)
    );
    let device_pos = m * local_pos + instance.transform_translate;

    // Convert device pixels to clip space [-1, 1].
    let clip_x = ((device_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((device_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0; // flip Y

    out.position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.color = instance.color;
    // UV carries the EXPANDED normalized coordinate so that the fragment's
    // `(uv - 0.5) * rect_size` recovers the TRUE centered local position even on
    // the expanded fringe (uv ranges slightly outside [0,1] there). This keeps
    // the SDF distance measured to the true rect regardless of quad expansion.
    out.uv = exp_pos;
    // rect_size = local width x height; the SDF evaluates distance in this space.
    // `bandCoverage` scales the local distance to device pixels for a ~1 device-px AA band.
    out.rect_size = instance.bounds.zw;
    out.corner_radii = instance.corner_radii;
    // world_pos is the device-pixel position, used by the SDF clip test.
    out.world_pos = device_pos;
    out.clip_place = placeInClip(instance.clip_id, device_pos);
    out.clip_id = instance.clip_id;
    out.shape_flags = instance.shape_flags;
    out.stroke_width = instance.stroke_width;

    return out;
}

// =============================================================================
// Fragment Shader (SDF-based with SDF clip support)
// =============================================================================

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Convert UV [0,1] to centered coordinates [-size/2, size/2]
    let p = (in.uv - 0.5) * in.rect_size;
    let is_superellipse = (in.shape_flags & RECT_FLAG_SUPERELLIPSE) != 0u;
    let aliased = (in.shape_flags & RECT_FLAG_ALIASED) != 0u;
    let band = in.stroke_width > 0.0;
    // Screen derivatives are taken in uniform control flow, before branching on
    // `aliased`, `band` or `is_superellipse`.
    let derivatives = screenDerivatives(p);
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);

    let half_raw = in.rect_size * 0.5;
    var alpha = 0.0;
    if (aliased) {
        var shape_dist = 0.0;
        if (is_superellipse) {
            shape_dist = sdRoundedSuperellipse(p, half_raw, in.corner_radii);
        } else {
            shape_dist = sdRoundedBox(p, half_raw, in.corner_radii);
        }
        alpha = step(concentricBand(shape_dist, in.stroke_width), 0.0);
    } else {
        // A box thinner than a device pixel covers its area (`subpixelShape`).
        // A band's box is admitted by the recorder only when its two sides stay
        // apart (`bands::band_sides_stay_apart`); a thin band grows in
        // `bandCoverage`.
        var shape: SubpixelShape;
        var half = half_raw;
        if (!band) {
            shape = subpixelShape(
                p,
                derivatives,
                half_raw,
                roundedBoxArea(half_raw, in.corner_radii, is_superellipse),
                false,
            );
            half = shape.grown;
        }
        var shape_dist = 0.0;
        var normal = vec2<f32>(0.0);
        if (is_superellipse) {
            shape_dist = sdRoundedSuperellipse(p, half, in.corner_radii);
            normal = sdRoundedSuperellipseNormal(p, half, in.corner_radii);
        } else {
            shape_dist = sdRoundedBox(p, half, in.corner_radii);
            normal = sdRoundedBoxNormal(p, half, in.corner_radii);
        }
        // A positive width draws the band `-w <= d <= 0` (ADR-0427 §1). Its
        // normal is the shape's up to sign, which `bandCoverage` does not read.
        let coverage = bandCoverage(shape_dist, in.stroke_width, derivatives, normal);
        if (band) {
            alpha = coverage;
        } else {
            alpha = subpixelCoverage(shape, coverage);
        }
    }

    // Return color with antialiased alpha, modulated by clip alpha
    return vec4<f32>(in.color.rgb, in.color.a * alpha * clip_alpha);
}
