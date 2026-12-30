// Instanced rounded box whose corners are ellipses, four independent `(rx, ry)`
// (`EllipticalRectInstance`, ADR-0427 §1): the light variant beside
// `rect_instanced.wgsl`, so a box with circular corners keeps the cheaper
// one-radius field. One instance draws the box's fill, a stroke centred on its
// contour, the ring between it and a second box nested in it, or the band of a
// border whose sides differ (ADR-0561).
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
//
// A sided band is a ring whose hole follows from the widths of the sides. Its
// colour at a point is that of the side the point is least deep in, and two
// colours are mixed over the pixel their joint crosses, premultiplied, so no
// part of that pixel is left to the background.

// Bit 2 of `shape_flags` (`ELLIPTICAL_FLAG_RING`): the instance draws its box
// less the box `inner_insets` cuts from it.
const ELLIPTICAL_FLAG_RING: u32 = 4u;

// Bit 4 of `shape_flags` (`ELLIPTICAL_FLAG_SIDES`): the band of a border, each side in a colour of
// its own. `inner_insets` are the widths of the sides, and `hole_x` and `hole_y` hold the colours.
const ELLIPTICAL_FLAG_SIDES: u32 = 16u;

// The distance of a hole an instance without one gives it: far outside every
// pixel, so its coverage is zero.
const NO_EDGE: f32 = 1e30;

/// The corners of the hole the widths `sides` (`[left, top, right, bottom]`) leave of a box whose
/// corners are `radii_x` and `radii_y`: each less the two widths beside it, square where that
/// leaves nothing on an axis.
struct HoleCorners {
    x: vec4<f32>,
    y: vec4<f32>,
}

fn cornersInside(radii_x: vec4<f32>, radii_y: vec4<f32>, sides: vec4<f32>) -> HoleCorners {
    let x = radii_x - sides.xzzx;
    let y = radii_y - sides.yyww;
    let round = (x > vec4<f32>(0.0)) & (y > vec4<f32>(0.0));
    return HoleCorners(select(vec4<f32>(0.0), x, round), select(vec4<f32>(0.0), y, round));
}

/// The centre of a hole `sides` inside a box of `size`, relative to the box's, and its half size.
fn holeBox(size: vec2<f32>, sides: vec4<f32>) -> vec4<f32> {
    return vec4<f32>((sides.xy - sides.zw) * 0.5, (size - sides.xy - sides.zw) * 0.5);
}

/// The depth of a side without a width: no point is less deep in any other.
const NO_DEPTH: f32 = 1e30;

/// How deep a point is in one side of a band, or in the nearer of several.
struct SideDepth {
    /// The distance from the side's outer edge over its width.
    depth: f32,
    /// The gradient of `depth`.
    slope: vec2<f32>,
    /// The side's colour, premultiplied.
    color: vec4<f32>,
}

/// The side `width` wide that a point lies `distance` inside of, `inward` pointing into the box.
fn sideDepth(distance: f32, width: f32, inward: vec2<f32>, packed: vec2<u32>) -> SideDepth {
    let straight = vec4<f32>(unpack2x16float(packed.x), unpack2x16float(packed.y));
    var side = SideDepth(NO_DEPTH, vec2<f32>(0.0), vec4<f32>(0.0));
    if (width > 0.0) {
        // A point of the fringe outside the box is as deep as the edge beside it.
        side.depth = max(distance, 0.0) / width;
        side.slope = inward / width;
        side.color = vec4<f32>(straight.rgb * straight.a, straight.a);
    }
    return side;
}

/// The nearer of two sides, their colours mixed over the pixel on the line where both are as near.
fn nearerSide(a: SideDepth, b: SideDepth, derivatives: ScreenDerivatives) -> SideDepth {
    let past = a.depth - b.depth;
    let pixel = max(normalPixel(derivatives, a.slope - b.slope), 1e-20);
    var nearer = a;
    if (past > 0.0) {
        nearer = b;
    }
    nearer.color = mix(a.color, b.color, clamp(past / pixel + 0.5, 0.0, 1.0));
    return nearer;
}

/// The colour of the band at `p`, relative to the centre of a box of half size `half` whose sides
/// are `widths` (`[left, top, right, bottom]`) wide, not premultiplied.
fn bandColor(
    p: vec2<f32>,
    half: vec2<f32>,
    widths: vec4<f32>,
    left_top: vec4<u32>,
    right_bottom: vec4<u32>,
    derivatives: ScreenDerivatives,
) -> vec4<f32> {
    let from_first = p + half;
    let from_last = half - p;
    let left = sideDepth(from_first.x, widths.x, vec2<f32>(1.0, 0.0), left_top.xy);
    let top = sideDepth(from_first.y, widths.y, vec2<f32>(0.0, 1.0), left_top.zw);
    let right = sideDepth(from_last.x, widths.z, vec2<f32>(-1.0, 0.0), right_bottom.xy);
    let bottom = sideDepth(from_last.y, widths.w, vec2<f32>(0.0, -1.0), right_bottom.zw);
    let across = nearerSide(left, right, derivatives);
    let down = nearerSide(top, bottom, derivatives);
    let color = nearerSide(across, down, derivatives).color;
    return vec4<f32>(color.rgb / max(color.a, 1e-6), color.a);
}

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
    // unclipped), and RECT_FLAG_ALIASED | ELLIPTICAL_FLAG_RING |
    // ELLIPTICAL_FLAG_SIDES. One location for both keeps every location under
    // 13, so the pipeline builds on a device whose `max_vertex_attributes` is
    // 13 (the painter's test
    // `a_device_of_two_fragment_uniforms_draws_under_a_clip_mask`).
    @location(8) clip_and_flags: vec2<u32>,
    @location(9) inner_insets: vec4<f32>,        // a ring's hole: [left, top, right, bottom] from bounds
    // The bits of the hole's horizontal and vertical semi-axes, or two colours each as half floats:
    // the left and the top side's, then the right and the bottom one's.
    @location(10) hole_x: vec4<u32>,
    @location(11) hole_y: vec4<u32>,
    @location(12) stroke_width: f32,             // a stroke centred on the contour; 0 fills
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    // `stepsThrough` the map of the box.
    @location(1) @interpolate(flat) steps: vec4<f32>,
    // The width and height of the box, then its middle (`middleInPass`).
    @location(2) @interpolate(flat) size_and_middle: vec4<f32>,
    @location(3) @interpolate(flat) radii_x: vec4<f32>,
    @location(4) @interpolate(flat) radii_y: vec4<f32>,
    @location(5) world_pos: vec2<f32>,
    @location(6) @interpolate(flat) clip_id: u32,
    @location(7) @interpolate(flat) shape_flags: u32,
    // The hole's centre relative to the box's and its half size, or the widths of a band's sides.
    @location(8) @interpolate(flat) inner_box: vec4<f32>,
    @location(9) @interpolate(flat) hole_x: vec4<u32>,
    @location(10) @interpolate(flat) hole_y: vec4<u32>,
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
    let is_sided = (instance.clip_and_flags.y & ELLIPTICAL_FLAG_SIDES) != 0u;
    let fringe = boxFringe(instance.transform);
    var middle =
        squareMiddle(vec4<f32>(instance.stroke_width), instance.radii_x, instance.radii_y, fringe);
    if is_ring {
        var hole = HoleCorners(
            bitcast<vec4<f32>>(instance.hole_x),
            bitcast<vec4<f32>>(instance.hole_y),
        );
        if is_sided {
            hole = cornersInside(instance.radii_x, instance.radii_y, insets);
        }
        middle = squareMiddle(insets, hole.x, hole.y, fringe);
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
    out.steps = stepsThrough(instance.transform);
    let centre = middleInPass(
        instance.transform,
        instance.transform_translate,
        instance.bounds,
        viewport.root_origin,
    );
    out.size_and_middle = vec4<f32>(instance.bounds.zw, centre);
    out.radii_x = instance.radii_x;
    out.radii_y = instance.radii_y;
    out.world_pos = device_pos;
    out.clip_place = placeInClip(instance.clip_and_flags.x, device_pos);
    out.clip_id = instance.clip_and_flags.x;
    out.shape_flags = instance.clip_and_flags.y | corner.flags;
    out.inner_box = select(holeBox(instance.bounds.zw, insets), insets, is_sided);
    out.hole_x = instance.hole_x;
    out.hole_y = instance.hole_y;
    out.stroke_width = instance.stroke_width;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let rect_size = in.size_and_middle.xy;
    let place = placeInBox(in.steps, in.size_and_middle.zw, in.position.xy);
    let p = place.p;
    let aliased = (in.shape_flags & RECT_FLAG_ALIASED) != 0u;
    let ring = (in.shape_flags & ELLIPTICAL_FLAG_RING) != 0u;
    let stroked = in.stroke_width > 0.0;
    // A stroke's bounds are its ink: the contour it is centred on lies half
    // the width inside them.
    let half_stroke = in.stroke_width * 0.5;
    let half = rect_size * 0.5 - half_stroke;
    let derivatives = place.derivatives;
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);
    let sided = (in.shape_flags & ELLIPTICAL_FLAG_SIDES) != 0u;
    if (in.shape_flags & BOX_FLAG_MIDDLE) != 0u && !sided {
        return vec4<f32>(in.color.rgb, in.color.a * clip_alpha);
    }
    var color = in.color;
    var hole_box = in.inner_box;
    var corners = HoleCorners(bitcast<vec4<f32>>(in.hole_x), bitcast<vec4<f32>>(in.hole_y));
    if (sided) {
        hole_box = holeBox(rect_size, in.inner_box);
        corners = cornersInside(in.radii_x, in.radii_y, in.inner_box);
        color = bandColor(p, half, in.inner_box, in.hole_x, in.hole_y, derivatives);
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
    let hole_p = p - hole_box.xy;
    let hole_half = hole_box.zw;
    let hole_shape = subpixelShape(
        hole_p,
        derivatives,
        hole_half,
        4.0 * hole_half.x * hole_half.y
            - CIRCLE_CORNER_CUT * dot(corners.x, corners.y),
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
            corners.x,
            corners.y,
        );
    }
    // A ring is its box's coverage less its hole's; a stroke is the band
    // `|d| <= w / 2`, the band of `bandCoverage` half the width out.
    let fill = subpixelCoverage(shape, sdfToAlpha(field.x, derivatives, field.yz));
    let hole_coverage = subpixelCoverage(hole_shape, sdfToAlpha(hole.x, derivatives, hole.yz));
    let stroke = bandCoverage(
        field.x - half_stroke,
        in.stroke_width,
        p,
        rect_size * 0.5,
        derivatives,
        field.yz,
        isUneven(derivatives),
    );
    let antialiased = select(select(fill, stroke, stroked), max(fill - hole_coverage, 0.0), ring);
    let hard_edged = select(
        select(step(field.x, 0.0), step(abs(field.x) - half_stroke, 0.0), stroked),
        max(step(field.x, 0.0) - step(hole.x, 0.0), 0.0),
        ring,
    );
    let alpha = select(antialiased, hard_edged, aliased);
    return vec4<f32>(color.rgb, color.a * alpha * clip_alpha);
}
