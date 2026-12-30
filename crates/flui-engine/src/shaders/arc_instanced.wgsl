// Instanced arc shader for FLUI (SDF-based, full-affine transform).
//
// Renders arcs (pie-slice sectors of a unit circle) in a single draw call via
// GPU instancing. Each instance carries: a 2×3 affine (2×2 linear + device
// center in the translation), start/sweep angles, and color.
//
// ## Affine transform design
//
// The vertex shader applies a full 2×3 affine to an ORIGIN-CENTERED unit disk:
//
//   local_pos  = unit_pos * radius                  // unit_pos ∈ [-1,1]², origin-centered
//   M          = mat2x2(transform.xy, transform.zw) // column-major 2×2
//   device     = M * local_pos + transform_translate.xy
//
// The device CENTER lives in `transform_translate` (added after M), so M never
// scales it.
//
// For the baked fast path (axis-aligned SrcOver arcs):
//   center_radius       = [0, 0, radius, 0]
//   transform           = diag(sx, sy)
//   transform_translate = [cx_dev, cy_dev]
//   → device = diag(sx,sy) * (unit*radius) + center_dev
//
// For the affine path (rotated SrcOver arcs):
//   center_radius       = [0, 0, 1, 0]   (unit circle, radius folded into M)
//   transform           = M_world * r     (col-major [a,b,c,d])
//   transform_translate = M_world * center_local + t_world
//
// ## Radial AA
//
// The edge is told by `length(unit_pos) - 1` over its slope in device pixels, a band one
// device pixel wide at any radius, rotation or anisotropic scale. The slope is worked out from the
// derivatives of `unit_pos`, which are the same over the whole quad, and not taken of the
// distance itself: that one bends, so its difference over a 2x2 block of pixels changes with
// where the block begins, and a page drawn in part would show another edge than the whole one.
//
// ## Angular AA
//
// The sector is bounded by two radial half-planes.
//
// The signed distance to each bounding half-plane is the 2D cross product of
// the edge ray with the query point (positive on the swept/inside side):
//
//   start_dir = (cos(start), sin(start))   [the ray at the start edge]
//   The inside of the sector is on the swept side of start_dir, where
//   cross(start_dir, unit_pos) ≥ 0:
//   d_start = cross(start_dir, unit_pos)
//           = start_dir.x*unit_pos.y - start_dir.y*unit_pos.x
//           = cos(start)*py - sin(start)*px
//
//   The sector ends at end_angle; the point must be on the opposite (right) side
//   of end_dir to still be inside:
//   d_end = -cross(end_dir, unit_pos) = sin(end)*px - cos(end)*py
//
// For a positive sweep (sweep > 0): inside = d_start ≥ 0 AND d_end ≥ 0
//   → angular_sdf = min(d_start, d_end)   (intersection of two half-planes)
//
// For sweep ≥ 2π (full circle): no angular cut — degrade to purely radial.
//
// For a sweep > π (the arc is the MAJORITY half — MORE than a semicircle):
//   The two half-planes' INTERSECTION is no longer the correct inside region;
//   the inside is actually the UNION: angular_sdf = max(d_start, d_end).
//   This is because for a 270° arc, a point at angle 180° is inside both the
//   "swept side of start" and "swept side of end" individually, so max works.
//
// For negative sweep (counter-clockwise): flip sign of both d_start and d_end.
//
// Each half-plane's distance is taken in device pixels the same way, before the two are joined.
//
// ## Outer-fringe quad expansion
//
// The quad is expanded ~1.5 device-px outward so the outer AA fringe rasterizes.
// Margin is computed in LOCAL units = 1.5 / (radius * column_length).
//
// ────────────────────────────────────────────────────────────────────────────

struct VertexInput {
    @location(0) position: vec2<f32>,  // Quad corner [0 to 1]
}

struct InstanceInput {
    @location(2) center_radius: vec4<f32>,      // [0, 0, radius, 0]
    @location(3) angles: vec4<f32>,             // [start_angle, sweep_angle, 0, 0]
    @location(4) color: vec4<f32>,              // [r, g, b, a] in 0-1 range
    @location(5) transform: vec4<f32>,          // 2×2 linear affine col-major: [a, b, c, d]
    @location(6) transform_translate: vec2<f32>,// [tx, ty]: device center
    @location(7) clip_id: u32,                  // index into @group(2) clip_table (0 = unclipped)
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    // Unit-disk coordinate: `unit_pos = expanded_unit_quad * 2 - 1`, scaled by
    // the fringe expansion.
    @location(1) unit_pos: vec2<f32>,
    @location(2) @interpolate(flat) start_angle: f32,
    @location(3) @interpolate(flat) sweep_angle: f32,
    @location(4) world_pos: vec2<f32>,
    @location(5) @interpolate(flat) clip_id: u32,
    @location(6) clip_place: vec2<f32>,
}

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

// =============================================================================
// Vertex Shader
// =============================================================================

@vertex
fn vs_main(
    vertex: VertexInput,
    instance: InstanceInput,
) -> VertexOutput {
    var out: VertexOutput;

    let radius = instance.center_radius.z;

    // Map the unit quad [0,0]–[1,1] to the unit-disk local space [-1,1]²,
    // expanded outward by a ~1.5 device-px AA fringe.
    //
    // Margin in LOCAL units = 1.5 / (radius * column_length), so the fringe
    // stays ~1.5 device-px at any zoom / scale.
    let fringe_device = 1.5;
    let col0_len = length(instance.transform.xy); // |x-column|
    let col1_len = length(instance.transform.zw); // |y-column|
    let r_safe = max(radius, 1e-6);
    let margin_unit = vec2<f32>(
        fringe_device / max(col0_len * r_safe, 1e-6),
        fringe_device / max(col1_len * r_safe, 1e-6),
    );
    // Expand the [-1,1] quad to [-(1+e), 1+e].
    let base_unit = vertex.position * 2.0 - 1.0; // [-1, 1]
    let exp_unit  = base_unit * (1.0 + margin_unit); // [-(1+e), 1+e]

    // Local-space position: the expanded unit coord scaled by radius,
    // ORIGIN-centered. The device CENTER is in `transform_translate` (added
    // AFTER M below) so it is never scaled by M.
    let local_pos = exp_unit * r_safe;

    // Apply the full 2×3 affine: device = M * local + t.
    // transform = [a, b, c, d] column-major: x-col=(a,b), y-col=(c,d).
    let m = mat2x2<f32>(
        instance.transform.xy,  // x-column (a, b)
        instance.transform.zw,  // y-column (c, d)
    );
    let device_pos = m * local_pos + instance.transform_translate.xy;

    // Convert device pixels to clip space [-1, 1].
    let clip_x = ((device_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((device_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0; // flip Y

    out.position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.color = instance.color;
    // Pass the EXPANDED unit coord to the fragment. The SDF evaluates
    // `length(unit_pos) - 1.0` relative to the true unit-circle edge
    // even on the expanded fringe.
    out.unit_pos    = exp_unit;
    out.start_angle = instance.angles.x;
    out.sweep_angle = instance.angles.y;
    out.world_pos   = device_pos;
    out.clip_place = placeInClip(instance.clip_id, device_pos);
    out.clip_id     = instance.clip_id;

    return out;
}

// =============================================================================
// Fragment Shader
// =============================================================================

// How much a distance that grows by one along `direction`, in unit coordinates, grows in a device pixel.
fn slopeOf(direction: vec2<f32>, across: vec2<f32>, down: vec2<f32>) -> f32 {
    return max(length(vec2<f32>(dot(direction, across), dot(direction, down))), 1e-6);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let unit_pos = in.unit_pos;
    let start    = in.start_angle;
    let sweep    = in.sweep_angle;

    // How far the unit coordinate goes in a device pixel to the right and in one down. Taken here,
    // before the first `return` and any branch on per-instance data: WebGPU admits derivatives in
    // uniform control flow alone.
    let across = dpdx(unit_pos);
    let down = dpdy(unit_pos);

    // Signed distance to the unit circle's edge, negative inside, over its slope a pixel.
    let from_centre = length(unit_pos);
    let outward = unit_pos / max(from_centre, 1e-6);
    let d_radial = (from_centre - 1.0) / slopeOf(outward, across, down);
    let radial_alpha = 1.0 - smoothstep(-0.5, 0.5, d_radial);

    let tau = 6.28318530718; // 2π
    let abs_sweep = abs(sweep);

    // Angular SDF design (positive sweep, screen Y-down):
    //
    //   start_dir = (cos(start), sin(start))    [the ray at the start edge]
    //   end_dir   = (cos(end), sin(end))         where end = start + sweep
    //
    // We want d_start ≥ 0 for points on the swept (inside) side of the start ray.
    // Using the 2D cross product of start_dir with unit_pos:
    //   cross(start_dir, P) = cos(start)*P.y - sin(start)*P.x
    // Positive cross = P is to the LEFT of start_dir.
    // For a positive-sweep (CW in screen coords) arc the inside is to the
    // LEFT of start → d_start = cos(start)*P.y - sin(start)*P.x.
    //
    // For the end edge the inside is to the RIGHT:
    //   d_end = -(cos(end)*P.y - sin(end)*P.x) = sin(end)*P.x - cos(end)*P.y
    //
    // For |sweep| ≤ π the inside is the INTERSECTION (both d ≥ 0):
    //   angular_sdf = min(d_start, d_end)
    //
    // For |sweep| > π the inside is the UNION (at least one d ≥ 0):
    //   angular_sdf = max(d_start, d_end)
    //
    // For negative sweep (CCW): flip both — equivalently negate unit_pos's
    // angular frame. We handle this by swapping start/end when sweep < 0
    // (equivalent to reflecting the problem into the positive-sweep case).
    let end_angle = start + sweep;

    // For negative sweep, treat as a positive-sweep arc from end→start.
    let a0 = select(start, end_angle, sweep < 0.0);
    let a1 = select(end_angle, start, sweep < 0.0);

    // Signed distances from each bounding half-plane.
    // d0 ≥ 0 → point is on the swept side of the a0 edge.
    // d1 ≥ 0 → point is on the swept side of the a1 edge.
    let from_start = vec2<f32>(-sin(a0), cos(a0));
    let from_end = vec2<f32>(sin(a1), -cos(a1));
    let d_start_hp = dot(from_start, unit_pos) / slopeOf(from_start, across, down);
    let d_end_hp = dot(from_end, unit_pos) / slopeOf(from_end, across, down);

    // Effective positive sweep angle (already normalized to ≥ 0 by the swap above).
    let pos_sweep = abs_sweep;

    // ≤ 180°: the sector is the INTERSECTION of both half-planes; > 180°:
    // the UNION (either half-plane suffices).
    let angular_sdf = select(
        max(d_start_hp, d_end_hp),
        min(d_start_hp, d_end_hp),
        pos_sweep <= 3.14159265358979,
    );

    // Full circle (|sweep| ≥ 2π): no angular cut, pure circle.
    let angular_alpha = select(
        smoothstep(-0.5, 0.5, angular_sdf),
        1.0,
        abs_sweep >= tau,
    );
    // With a coverage mask bound this returns the mask.
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);

    // Discard pixels fully outside the circle (fringe expansion safety) or
    // fully outside the angular sector.
    if radial_alpha < 0.001 {
        discard;
    }
    if angular_alpha < 0.001 {
        discard;
    }

    // ── Combine ───────────────────────────────────────────────────────────
    let alpha = radial_alpha * angular_alpha * clip_alpha;
    if alpha < 0.001 {
        discard;
    }

    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
