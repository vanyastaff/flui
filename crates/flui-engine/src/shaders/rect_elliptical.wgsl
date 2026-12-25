// Instanced rounded box whose corners are ellipses, four independent `(rx, ry)`
// (`EllipticalRectInstance`, ADR-0427 §1): the light variant beside
// `rect_instanced.wgsl`, so a box with circular corners keeps the cheaper
// one-radius field. One instance draws the box's fill, a stroke centred on its
// contour, or the ring between it and a second box nested in it.
//
// The vertex stage is `rect_instanced.wgsl`'s: local bounds under a full 2x3
// affine, the ring grown by a 1.5 device-pixel fringe. The fragment measures
// in local units the Euclidean distance to the box intersected with each
// corner's ellipse wherever the point lies in that corner's radius box or
// level with it inside the box (`ellipticalCorner`). Every corner is
// consulted, not only the quadrant's, since an elliptical corner may reach
// past the box's midpoint, and the hole a border leaves may have one longer than its side, whose
// arc the side cuts.
//
// A fill is its box's coverage, a ring its box's less its hole's, each box
// drawn as `subpixelShape` describes where it is thinner than a device pixel;
// a stroke is the band within half its width of the contour, drawn as
// `bandCoverage` draws a band.

// Bit 2 of `shape_flags` (`ELLIPTICAL_FLAG_RING`): the instance draws its box
// less the box `inner_insets` cuts from it.
const ELLIPTICAL_FLAG_RING: u32 = 4u;

// The distance of a hole an instance without one gives it: far outside every
// pixel, so its coverage is zero.
const NO_EDGE: f32 = 1e30;

struct VertexInput {
    /// The name of a corner (`include/box_parts.wgsl`).
    @location(0) position: vec2<f32>,
}

// Per-instance data, 148 bytes.
struct InstanceInput {
    @location(2) bounds: vec4<f32>,              // [x_local, y_local, width_local, height_local]
    @location(3) color: vec4<f32>,               // [r, g, b, a] in 0-1 range
    @location(4) radii_x: vec4<f32>,             // [tl, tr, br, bl] horizontal semi-axes
    @location(5) radii_y: vec4<f32>,             // [tl, tr, br, bl] vertical semi-axes
    @location(6) transform: vec4<f32>,           // 2x2 linear affine col-major: [a, b, c, d]
    @location(7) transform_translate: vec2<f32>, // [tx, ty]
    // [clip_id, shape_flags]: the index into @group(2) clip_table (0 =
    // unclipped), and RECT_FLAG_ALIASED | ELLIPTICAL_FLAG_RING. One location
    // for both keeps every location under 13, so the pipeline builds on a
    // device whose `max_vertex_attributes` is 13 (the painter's test
    // `a_device_of_two_fragment_uniforms_draws_under_a_clip_mask`).
    @location(8) clip_and_flags: vec2<u32>,
    @location(9) inner_insets: vec4<f32>,        // a ring's hole: [left, top, right, bottom] from bounds
    @location(10) inner_radii_x: vec4<f32>,      // the hole's horizontal semi-axes
    @location(11) inner_radii_y: vec4<f32>,      // the hole's vertical semi-axes
    @location(12) stroke_width: f32,             // a stroke centred on the contour; 0 fills
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) rect_size: vec2<f32>,
    @location(3) @interpolate(flat) radii_x: vec4<f32>,
    @location(4) @interpolate(flat) radii_y: vec4<f32>,
    @location(5) world_pos: vec2<f32>,
    @location(6) @interpolate(flat) clip_id: u32,
    @location(7) @interpolate(flat) shape_flags: u32,
    // The hole's centre relative to the box's and its half size.
    @location(8) @interpolate(flat) inner_box: vec4<f32>,
    @location(9) @interpolate(flat) inner_radii_x: vec4<f32>,
    @location(10) @interpolate(flat) inner_radii_y: vec4<f32>,
    @location(11) @interpolate(flat) stroke_width: f32,
    @location(12) clip_place: vec2<f32>,
}

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;
    let insets = instance.inner_insets;
    let is_ring = (instance.clip_and_flags.y & ELLIPTICAL_FLAG_RING) != 0u;
    let fringe = boxFringe(instance.transform);
    var middle =
        squareMiddle(vec4<f32>(instance.stroke_width), instance.radii_x, instance.radii_y, fringe);
    if is_ring {
        middle = squareMiddle(insets, instance.inner_radii_x, instance.inner_radii_y, fringe);
    }
    let corner = boxCorner(
        vertex.position,
        instance.bounds.zw,
        instance.transform,
        middle,
        is_ring || instance.stroke_width > 0.0,
    );
    let local_pos = corner.uv * instance.bounds.zw + instance.bounds.xy;

    let m = mat2x2<f32>(instance.transform.xy, instance.transform.zw);
    let device_pos = m * local_pos + instance.transform_translate;

    let clip_x = ((device_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((device_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    out.position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.color = instance.color;
    // The expanded coordinate, so `(uv - 0.5) * rect_size` is the true
    // centred local position on the fringe too.
    out.uv = corner.uv;
    out.rect_size = instance.bounds.zw;
    out.radii_x = instance.radii_x;
    out.radii_y = instance.radii_y;
    out.world_pos = device_pos;
    out.clip_place = placeInClip(instance.clip_and_flags.x, device_pos);
    out.clip_id = instance.clip_and_flags.x;
    out.shape_flags = instance.clip_and_flags.y | corner.flags;
    out.inner_box = vec4<f32>(
        (insets.xy - insets.zw) * 0.5,
        (instance.bounds.zw - insets.xy - insets.zw) * 0.5,
    );
    out.inner_radii_x = instance.inner_radii_x;
    out.inner_radii_y = instance.inner_radii_y;
    out.stroke_width = instance.stroke_width;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let p = (in.uv - 0.5) * in.rect_size;
    let aliased = (in.shape_flags & RECT_FLAG_ALIASED) != 0u;
    let ring = (in.shape_flags & ELLIPTICAL_FLAG_RING) != 0u;
    let stroked = in.stroke_width > 0.0;
    // A stroke's bounds are its ink: the contour it is centred on lies half
    // the width inside them.
    let half_stroke = in.stroke_width * 0.5;
    let half = in.rect_size * 0.5 - half_stroke;
    // Every derivative is taken here, before the first branch on a
    // per-fragment value: the fields below branch per fragment
    // (`ellipticalCorner`) and on the instance's form, and the clip may
    // discard. The hole's position differs from `p` by a flat offset, so it
    // has `p`'s derivatives.
    let derivatives = screenDerivatives(p);
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);
    if (in.shape_flags & BOX_FLAG_MIDDLE) != 0u {
        return vec4<f32>(in.color.rgb, in.color.a * clip_alpha);
    }
    // A box thinner than a device pixel covers its area (`subpixelShape`), a
    // ring's hole too; an aliased box keeps its size, and a stroke reads its
    // contour where it lies (`bandCoverage` draws a thin stroke).
    let shape = subpixelShape(
        p,
        derivatives,
        half,
        4.0 * half.x * half.y - CIRCLE_CORNER_CUT * dot(in.radii_x, in.radii_y),
        false,
    );
    let hole_p = p - in.inner_box.xy;
    let hole_half = in.inner_box.zw;
    let hole_shape = subpixelShape(
        hole_p,
        derivatives,
        hole_half,
        4.0 * hole_half.x * hole_half.y
            - CIRCLE_CORNER_CUT * dot(in.inner_radii_x, in.inner_radii_y),
        false,
    );
    let field = ellipticalRoundedBoxField(
        p,
        select(shape.grown, half, aliased || stroked),
        in.radii_x,
        in.radii_y,
    );
    var hole = vec3<f32>(NO_EDGE, field.yz);
    if (ring) {
        hole = ellipticalRoundedBoxField(
            hole_p,
            select(hole_shape.grown, hole_half, aliased),
            in.inner_radii_x,
            in.inner_radii_y,
        );
    }
    // A ring is its box's coverage less its hole's; a stroke is the band
    // `|d| <= w / 2`, the band of `bandCoverage` half the width out.
    let fill = subpixelCoverage(shape, sdfToAlpha(field.x, derivatives, field.yz));
    let hole_coverage = subpixelCoverage(hole_shape, sdfToAlpha(hole.x, derivatives, hole.yz));
    let stroke = bandCoverage(field.x - half_stroke, in.stroke_width, derivatives, field.yz);
    let antialiased = select(select(fill, stroke, stroked), max(fill - hole_coverage, 0.0), ring);
    let hard_edged = select(
        select(step(field.x, 0.0), step(abs(field.x) - half_stroke, 0.0), stroked),
        max(step(field.x, 0.0) - step(hole.x, 0.0), 0.0),
        ring,
    );
    let alpha = select(antialiased, hard_edged, aliased);
    return vec4<f32>(in.color.rgb, in.color.a * alpha * clip_alpha);
}
