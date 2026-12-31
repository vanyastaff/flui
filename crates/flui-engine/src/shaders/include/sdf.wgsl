// Shared analytic 2D signed-distance fields, outward normals, and L2 screen-space AA.
//
// Prepended in `shaders.rs` to each clip (`CLIP_CARRIED` and its siblings), so every
// shape and shadow pipeline evaluates one canonical definition.

const RECT_FLAG_ALIASED: u32 = 1u;
const RECT_FLAG_SUPERELLIPSE: u32 = 2u;

fn sdRoundedBox(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    let r3 = select(r2.x, r2.y, p.y > 0.0);
    let q = abs(p) - b + vec2<f32>(r3);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r3;
}

/// Rounded superellipse SDF (`n = 4` squircle) with per-corner radii.
///
/// Paired with `flui_painting::paint::Path::from_rsuperellipse` and pinned across
/// the boundary by `rsuperellipse_readback` and `clip_layer_readback`. Factoring
/// `m = max(outer.x, outer.y)` before raising to the fourth power prevents `f32`
/// overflow when `r3` is tiny (`<= 1e-10`) on straight edges.
fn sdRoundedSuperellipse(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    let r3 = select(r2.x, r2.y, p.y > 0.0);
    let q = abs(p) - b + vec2<f32>(r3);

    var distance = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0)));
    if (q.x < 0.0 && q.y < 0.0) {
        distance = max(q.x, q.y) - r3;
    } else if (r3 > 0.0) {
        let outer = max(q, vec2<f32>(0.0));
        let m = max(outer.x, outer.y);
        if (m > 0.0) {
            let u = outer / m;
            let u2 = u * u;
            let norm4 = sqrt(sqrt(u2.x * u2.x + u2.y * u2.y));
            let u3 = u * u2;
            let grad_len = max(length(u3) / max(norm4 * norm4 * norm4, 1e-20), 1e-6);
            distance = (m * norm4 - r3) / grad_len;
        } else {
            distance = -r3;
        }
    }
    return distance;
}

fn sdRoundedBoxNormal(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> vec2<f32> {
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    let r3 = select(r2.x, r2.y, p.y > 0.0);
    let q = abs(p) - b + vec2<f32>(r3);
    let outer = max(q, vec2<f32>(0.0));
    let side = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), q.x > q.y);
    let unsigned = select(side, outer / max(length(outer), 1e-20), max(q.x, q.y) > 0.0);
    return unsigned * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
}

fn sdRoundedSuperellipseNormal(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> vec2<f32> {
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    let r3 = select(r2.x, r2.y, p.y > 0.0);
    let q = abs(p) - b + vec2<f32>(r3);
    let outer = max(q, vec2<f32>(0.0));
    let u = outer / max(max(outer.x, outer.y), 1e-20);
    let u3 = u * u * u;
    let grad = select(outer, u3, r3 > 0.0);
    let corner = grad / max(length(grad), 1e-20);
    let side = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), q.x > q.y);
    let unsigned = select(side, corner, max(q.x, q.y) > 0.0);
    return unsigned * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
}

/// Distance and unit outward normal `(d, n.x, n.y)` of the ellipse with semi-axes `r`
/// centred at the origin, at `q` in its positive quadrant (`q > 0`, `r > 0`): the implicit
/// `|q / r| - 1` over the length of its gradient, zero exactly on the ellipse and the
/// distance to first order beside it. The larger of `q / r` is factored out so that a far
/// `q` does not overflow. A shadow's elliptical corner (`effects/shadow.wgsl`) evaluates
/// it; a rounded box's corner takes the Euclidean distance (`ellipticalCorner`).
fn ellipseQuadrantField(q: vec2<f32>, r: vec2<f32>) -> vec3<f32> {
    let u = q / r;
    let m = max(u.x, u.y);
    let v = u / m;
    let lv = max(length(v), 1e-20);
    let grad = vec2<f32>(v.x / r.x, v.y / r.y) / lv;
    let grad_len = max(length(grad), 1e-20);
    return vec3<f32>((m * lv - 1.0) / grad_len, grad / grad_len);
}

/// The point of the ellipse with semi-axes `r` centred at the origin nearest
/// `q`, both in the positive quadrant (`q >= 0`, `r > 0`), inside the ellipse
/// or outside it. The point `r * t` is found by three steps of Chatfield's
/// trig-free iteration ("A Simple Method for Distance to Ellipse", 2017), each
/// of which moves `t` along the ellipse's circle of curvature at the current
/// point. `elliptical_stroke_readback.rs` holds the edges drawn from it
/// against the exact ellipse, for semi-axes up to 31:1.
fn ellipseNearestPoint(q: vec2<f32>, r: vec2<f32>) -> vec2<f32> {
    // The centre of curvature at `r * t` is `evolute * t^3`.
    let evolute = (r.x * r.x - r.y * r.y) * vec2<f32>(1.0 / r.x, -1.0 / r.y);
    var t = vec2<f32>(0.70710678);
    for (var iteration = 0; iteration < 3; iteration++) {
        let centre = evolute * t * t * t;
        let reach = length(r * t - centre) / max(length(q - centre), 1e-20);
        t = clamp(((q - centre) * reach + centre) / r, vec2<f32>(0.0), vec2<f32>(1.0));
        t = t / max(length(t), 1e-20);
    }
    return r * t;
}

/// The unit outward normal of the ellipse with semi-axes `r` at its point
/// `on`.
fn ellipseNormal(on: vec2<f32>, r: vec2<f32>) -> vec2<f32> {
    let gradient = on / (r * r);
    return gradient / max(length(gradient), 1e-20);
}

/// `field` (distance and normal) intersected with the corner whose outward
/// signs are `csgn`, at `p` centred in a box of half size `b`. A corner zero
/// on either axis is square and leaves `field` as it is.
///
/// The box is convex, so inside it the distance to its contour is the least
/// distance to a line that touches it, and every candidate below is the
/// distance to a point of the contour or to such a line: the largest signed
/// value over the box's sides and its corners is the distance. Where `p`
/// lies in the corner's radius box, the candidate is the Euclidean distance
/// to the corner's ellipse, outside the contour or inside it. Where it lies
/// inside the box beside the radius box, level with it on one axis, the arc
/// can still be nearer than any side (a corner tall and narrow, a stroke wide
/// enough to reach past it), and the candidate is the distance to the arc's
/// tangent at the better of two points: the nearest point of the ellipse to
/// `p` clamped into the radius box, and the arc's point level with `p`. A
/// tangent away from the nearest one moves the distance by the square of its
/// angle; the stroke readback of `elliptical_stroke_readback.rs` holds the
/// inner edge this draws past a corner 5 by 24.
fn ellipticalCorner(
    field: vec3<f32>,
    p: vec2<f32>,
    b: vec2<f32>,
    r: vec2<f32>,
    csgn: vec2<f32>,
) -> vec3<f32> {
    let q = csgn * p - b + r;
    var corner = field;
    // A branch on the point's corner, so a point level with no radius box
    // pays nothing. It is per fragment: every shader that evaluates this
    // field takes its derivatives before it (`ScreenDerivatives`).
    if (all(r > vec2<f32>(0.0)) && any(q > vec2<f32>(0.0))) {
        let nearest = ellipseNearestPoint(max(q, vec2<f32>(1e-20)), r);
        let nearest_normal = ellipseNormal(nearest, r);
        var candidate = vec3<f32>(0.0);
        var applies = true;
        if (all(q > vec2<f32>(0.0))) {
            let u = q / r;
            let distance = length(q - nearest);
            candidate = vec3<f32>(select(distance, -distance, dot(u, u) < 1.0), nearest_normal);
        } else {
            // The arc's point level with `q` on the axis on which `q` lies
            // within the radius box, as a point `r * t` of the ellipse.
            let level_x = clamp(q.x / r.x, 0.0, 1.0);
            let level_y = clamp(q.y / r.y, 0.0, 1.0);
            let level = select(
                vec2<f32>(level_x, sqrt(max(1.0 - level_x * level_x, 0.0))),
                vec2<f32>(sqrt(max(1.0 - level_y * level_y, 0.0)), level_y),
                q.x < 0.0,
            );
            let level_normal = ellipseNormal(r * level, r);
            // The distance from `q` inside to the tangent whose normal is `n`.
            let nearest_gap = length(r * nearest_normal) - dot(q, nearest_normal);
            let level_gap = length(r * level_normal) - dot(q, level_normal);
            candidate = select(
                vec3<f32>(-nearest_gap, nearest_normal),
                vec3<f32>(-level_gap, level_normal),
                level_gap < nearest_gap,
            );
            applies = all(abs(p) <= b);
        }
        candidate = vec3<f32>(candidate.x, candidate.yz * csgn);
        corner = select(field, candidate, applies && candidate.x > field.x);
    }
    return corner;
}

/// Distance and unit outward normal `(d, n.x, n.y)` of the box of half size
/// `b` whose corners are the ellipses `(rx[i], ry[i])`, in `[tl, tr, br, bl]`
/// order, at `p` centred in it. Every radius box is consulted, not only the
/// quadrant's, since a corner may reach past the box's midpoint. The distance
/// is Euclidean on both sides of the contour, not only at it
/// (`ellipticalCorner`): a stroke centred on the contour reads it half the
/// stroke's width away (`rect_elliptical.wgsl`).
fn ellipticalRoundedBoxField(
    p: vec2<f32>,
    b: vec2<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
) -> vec3<f32> {
    let sgn = select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    let q = abs(p) - b;
    let outer = max(q, vec2<f32>(0.0));
    let side = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), q.x > q.y);
    let normal = select(side, outer / max(length(outer), 1e-20), max(q.x, q.y) > 0.0) * sgn;
    var field = vec3<f32>(min(max(q.x, q.y), 0.0) + length(outer), normal);
    field = ellipticalCorner(field, p, b, vec2<f32>(rx.x, ry.x), vec2<f32>(-1.0, -1.0));
    field = ellipticalCorner(field, p, b, vec2<f32>(rx.y, ry.y), vec2<f32>(1.0, -1.0));
    field = ellipticalCorner(field, p, b, vec2<f32>(rx.z, ry.z), vec2<f32>(1.0, 1.0));
    field = ellipticalCorner(field, p, b, vec2<f32>(rx.w, ry.w), vec2<f32>(-1.0, 1.0));
    return field;
}

/// The signed distance to the band `-width <= d <= 0` of a shape whose exact
/// distance is `d`: the ring between the shape and the shape deflated by
/// `width` (ADR-0427 §1). A width of zero or less returns `d`, the fill.
fn concentricBand(d: f32, width: f32) -> f32 {
    let half_width = width * 0.5;
    return select(d, abs(d + half_width) - half_width, width > 0.0);
}

/// How far a step of one device pixel to the right and one down move the place in a box, in the
/// box's units.
struct ScreenDerivatives {
    dx: vec2<f32>,
    dy: vec2<f32>,
}

/// The steps of a box that the 2x2 map `linear` (column by column) takes to the screen, `dx` in
/// `xy` and `dy` in `zw`: the columns of the map's inverse.
///
/// The map is divided by its largest term first, so that a chart whose axis runs in nanoseconds,
/// a hundred thousand millionth of a pixel each, keeps its inverse. The bounds under both divisors
/// hold the steps finite for a map onto a line, which has none.
fn stepsThrough(linear: vec4<f32>) -> vec4<f32> {
    let largest = max(max(abs(linear.x), abs(linear.y)), max(abs(linear.z), abs(linear.w)));
    let scale = max(largest, 1e-18);
    let turn = linear / scale;
    let area = turn.x * turn.w - turn.y * turn.z;
    let kept = select(max(area, 1e-18), min(area, -1e-18), area < 0.0);
    return vec4<f32>(turn.w, -turn.y, -turn.z, turn.x) / kept / scale;
}

/// `value` as it was worked out, rounded there. Metal's compiler may put the terms of a sum in another
/// order, as if numbers had no end, and so round what the order written here keeps. It takes no term past
/// this: the number goes through its bits, of which one pattern, a NaN, would change.
fn roundedToFloat(value: vec2<f32>) -> vec2<f32> {
    return bitcast<vec2<f32>>(min(bitcast<vec2<u32>>(value), vec2<u32>(0xfffffffeu)));
}

/// Where the middle of `bounds` (`[x, y, width, height]`) lies in the pass, in device pixels from
/// its first texel, under the map `linear` and `translate`. The pass begins at `origin`.
///
/// The place of the box and the origin, both large far down a page, are subtracted before the half
/// size is added: past 2^23 pixels an `f32` holds their difference and not the half.
fn middleInPass(linear: vec4<f32>, translate: vec2<f32>, bounds: vec4<f32>, origin: vec2<f32>) -> vec2<f32> {
    let map = mat2x2<f32>(linear.xy, linear.zw);
    let corner = roundedToFloat(map * bounds.xy + roundedToFloat(translate - origin));
    return corner + map * (0.5 * bounds.zw);
}

/// Where a pixel lies in a box.
struct PlaceInBox {
    /// From the middle of the box, in its units.
    p: vec2<f32>,
    derivatives: ScreenDerivatives,
}

/// Where the pixel whose centre is `pixel` lies in a box whose middle is at `middle`
/// (`middleInPass`) and whose steps are `steps` (`stepsThrough`). `pixel` is the fragment's
/// `@builtin(position)`, which is that centre exactly.
///
/// It rests on the pixel's centre and on flat values alone. A place the card interpolates, or
/// steps taken of it by `dpdx`, are a little off, by other amounts in a pass over the whole target
/// and one over a part: the pixels along a side that stands on the grid would then let what lies
/// beneath through.
fn placeInBox(steps: vec4<f32>, middle: vec2<f32>, pixel: vec2<f32>) -> PlaceInBox {
    let derivatives = ScreenDerivatives(steps.xy, steps.zw);
    let across = pixel - middle;
    return PlaceInBox(derivatives.dx * across.x + derivatives.dy * across.y, derivatives);
}

/// Local units per device pixel along `normal`: the length of the screen
/// gradient of a distance whose gradient is `normal`, at the position whose
/// screen derivatives are `derivatives`.
fn normalPixel(derivatives: ScreenDerivatives, normal: vec2<f32>) -> f32 {
    return length(vec2<f32>(dot(normal, derivatives.dx), dot(normal, derivatives.dy)));
}

/// Units of `p` per device pixel along each axis of `p`, the length of the screen gradient of
/// each of its components.
fn axisPixels(derivatives: ScreenDerivatives) -> vec2<f32> {
    let dx = derivatives.dx;
    let dy = derivatives.dy;
    return vec2<f32>(length(vec2<f32>(dx.x, dy.x)), length(vec2<f32>(dx.y, dy.y)));
}

/// The smoothstep edge one device pixel (`pixel` local units) wide, centred
/// on `dist = 0`: 1 inside, 0 outside.
fn edgeCoverage(dist: f32, pixel: f32) -> f32 {
    let edge_width = max(pixel * 0.5, 1e-6);
    return 1.0 - smoothstep(-edge_width, edge_width, dist);
}

fn sdfToAlpha(dist: f32, derivatives: ScreenDerivatives, normal: vec2<f32>) -> f32 {
    return edgeCoverage(dist, normalPixel(derivatives, normal));
}

/// Whether the map from `p` to the screen, by the `derivatives` of `p`, scales one axis more than
/// another or leans them. Under any other, a pixel is as wide across each side of a box, so the
/// side nearest in the units of `p` is the nearest on the screen and answers for both. A part in
/// a thousand is rounding, and moves the coverage beside a side by less.
fn isUneven(derivatives: ScreenDerivatives) -> bool {
    let dx = derivatives.dx;
    let dy = derivatives.dy;
    // How far a step along each axis of the screen moves `p`, squared: equal and at a right angle
    // under a turn and a scale alone.
    let along = vec2<f32>(dot(dx, dx), dot(dy, dy));
    let lean = max(abs(along.x - along.y), abs(dot(dx, dy)));
    return lean > 1e-3 * (along.x + along.y);
}

/// The least coverage a side of the box of half size `half` leaves the pixel at `p`, where
/// `pixel` is a device pixel across each axis of `p` (`axisPixels`). A field answers for one side,
/// the nearest in the units of `p`; where a skew makes a pixel wider across another side, that one
/// may cut deeper into the pixel, and at a corner rounding would choose between them.
fn sideCoverage(p: vec2<f32>, half: vec2<f32>, pixel: vec2<f32>) -> f32 {
    let past = abs(p) - half;
    let deepest = max(past.x / max(pixel.x, 1e-30), past.y / max(pixel.y, 1e-30));
    return edgeCoverage(deepest, 1.0);
}

/// The length of the span `|x| <= width / 2` inside the pixel whose centre is
/// `x = s`, in device pixels. The pixels of a row cover the span exactly once,
/// so its samples at whole-pixel steps sum to `width` at every phase.
fn spanInPixel(s: f32, width: f32) -> f32 {
    return max(min(s + 0.5, width * 0.5) - max(s - 0.5, -width * 0.5), 0.0);
}

/// The part of an `r` by `r` corner square a circular corner of radius `r`
/// cuts away, over `r * r`: `1 - pi / 4`.
const CIRCLE_CORNER_CUT: f32 = 0.21460184;
/// The part an `n = 4` corner of `sdRoundedSuperellipse` cuts away, over
/// `r * r`: `1 - gamma(5/4)^2 / gamma(3/2)`.
const SQUIRCLE_CORNER_CUT: f32 = 0.07296272;

/// How a shape centred at the origin of `p`, of half size `half` along `p`'s
/// axes and of area `area` in `p`'s units, is drawn where it is thinner than
/// one device pixel, so that it covers its area at every phase and not the
/// half a smoothstep edge gives at its centre line. `subpixelShape` measures
/// it; `subpixelCoverage` applies it to the coverage of its field. The
/// field's one-pixel smoothstep edge, sampled at pixel centres, is off a
/// straight edge's exact coverage by up to a tenth of a pixel in each row the
/// edge crosses, so the sum of a shape a pixel or two across moves with the
/// phase (up to 28% over at two pixels); between one and two pixels the blend
/// toward the point coverage, exact at every phase, shrinks that error
/// (`BLEND_SUM_TOLERANCE` in `tests/thin_shape_coverage.rs`).
struct SubpixelShape {
    /// The half size the shape's field is evaluated at: each axis across which
    /// the shape is thinner than one device pixel grows to one pixel about the
    /// centre, the others keep their half size.
    grown: vec2<f32>,
    /// The shape's area over the grown shape's, the factor the grown field's
    /// coverage takes; exactly 1 when no axis grew.
    scale: f32,
    /// The coverage of the shape as its area spread evenly over a box about
    /// its centre: the shape's device bounding box, each side at least one
    /// pixel (`spanInPixel`). Unlike a field, its samples sum to the area at
    /// every phase, and none exceeds one, since a shape's area is at most its
    /// bounding box's.
    point_coverage: f32,
    /// How far the shape is drawn as its `point_coverage`: 1 while it is under
    /// one device pixel across both axes, falling to 0 at two pixels across
    /// its longer one.
    point_weight: f32,
    /// The `sideCoverage` of `grown`, which the coverage of the field never exceeds.
    side_coverage: f32,
}

/// Measures the shape `SubpixelShape` describes; `round` states that it is
/// the ellipse inscribed in its box, whose device bounding box is narrower
/// under a rotation. The edges `p.x = ±half.x` lie `2 * half.x / |grad p.x|`
/// device pixels apart under any affine map, so the shape's own axes measure
/// it whatever the rotation, skew or scale. `derivatives` are
/// `p`'s.
fn subpixelShape(
    p: vec2<f32>,
    derivatives: ScreenDerivatives,
    half: vec2<f32>,
    area: f32,
    round: bool,
) -> SubpixelShape {
    let jx = derivatives.dx;
    let jy = derivatives.dy;
    let pixel = axisPixels(derivatives);
    var shape: SubpixelShape;
    shape.grown = max(half, 0.5 * pixel);
    shape.side_coverage = sideCoverage(p, shape.grown, pixel);
    let ratio = half / max(shape.grown, vec2<f32>(1e-30));
    shape.scale = ratio.x * ratio.y;
    let extent = 2.0 * half / max(pixel, vec2<f32>(1e-30));
    shape.point_weight = clamp(2.0 - max(extent.x, extent.y), 0.0, 1.0);
    shape.point_coverage = 0.0;
    // Once the longer axis reaches two device pixels (`point_weight == 0`),
    // `subpixelCoverage` reads `grown` alone and skips `point_coverage`.
    if (shape.point_weight > 0.0) {
        // `p` is `J * (fragment - centre)` in device pixels, `J`'s columns `jx`
        // and `jy`: its inverse gives the fragment's device offset from the
        // centre, and `1 / |det J|` the device area of a unit of `p`'s area.
        let det = jx.x * jy.y - jy.x * jx.y;
        let inv_det = 1.0 / select(det, 1e-30, abs(det) < 1e-30);
        let offset = vec2<f32>(jy.y * p.x - jy.x * p.y, jx.x * p.y - jx.y * p.x) * inv_det;
        // The same inverse maps the box `|p| <= half` to its device bounding box
        // of half size `bound`: each row of the inverse summed over the box's
        // corners, or measured against the inscribed ellipse.
        let row_x = vec2<f32>(jy.y * half.x, jy.x * half.y) * inv_det;
        let row_y = vec2<f32>(jx.y * half.x, jx.x * half.y) * inv_det;
        let bound = select(
            vec2<f32>(abs(row_x.x) + abs(row_x.y), abs(row_y.x) + abs(row_y.y)),
            vec2<f32>(length(row_x), length(row_y)),
            round,
        );
        let spread = max(2.0 * bound, vec2<f32>(1.0));
        shape.point_coverage = area * abs(inv_det) / (spread.x * spread.y)
            * spanInPixel(offset.x, spread.x) * spanInPixel(offset.y, spread.y);
    }
    return shape;
}

/// The coverage `shape` draws from `coverage`, its field's coverage at
/// `shape.grown`: scaled to its area, blended toward its point coverage as it
/// shrinks below two device pixels. A shape two device pixels across its
/// longer axis and one across its shorter draws `coverage` exactly.
fn subpixelCoverage(shape: SubpixelShape, coverage: f32) -> f32 {
    let grown = min(coverage, shape.side_coverage) * shape.scale;
    return select(
        mix(grown, shape.point_coverage, shape.point_weight),
        grown,
        shape.point_weight <= 0.0,
    );
}

/// The area of the box of half size `half` whose corners are circles of the
/// radii `r`, or with `superellipse` the `n = 4` corners of
/// `sdRoundedSuperellipse`.
fn roundedBoxArea(half: vec2<f32>, r: vec4<f32>, superellipse: bool) -> f32 {
    let cut = select(CIRCLE_CORNER_CUT, SQUIRCLE_CORNER_CUT, superellipse);
    return 4.0 * half.x * half.y - cut * dot(r, r);
}

/// Coverage at `p` of the fill `d <= 0`, or for a positive `width` of the band
/// `-width <= d <= 0` (ADR-0427 §1), where `normal` is the unit normal of
/// `d`'s level set. A band thinner than one device pixel is drawn one device
/// pixel wide about its centre line, its coverage scaled by its width over
/// that pixel. Its coverage `s` pixels from the centre line is
/// `1 - smoothstep(0, 1, |s|)`, whose samples at whole-pixel steps sum to one
/// at every phase, so it covers its area. Each side of a ring so drawn reaches
/// one device pixel either side of its centre line, and `d` measures only the
/// nearer side, so the ring's two sides stay apart only in a box at least
/// `2 + width` device pixels across: the recorder sends a smaller one to its
/// path (`band_sides_stay_apart`, `record/batches/bands.rs`). A
/// band at least one device pixel wide is the `concentricBand` of `d`, and under an `uneven` map
/// (`isUneven`), where it is that wide across every side, the shape at `d` less the one at
/// `d + width`, each cut by its own sides (`sideCoverage`), where `half` is the half size of the
/// box about the band and `p` the position in it. `derivatives` are those of `p`.
fn bandCoverage(
    d: f32,
    width: f32,
    p: vec2<f32>,
    half: vec2<f32>,
    derivatives: ScreenDerivatives,
    normal: vec2<f32>,
    uneven: bool,
) -> f32 {
    let pixel = normalPixel(derivatives, normal);
    if (width <= 0.0) {
        return edgeCoverage(d, pixel);
    }
    // Where a pixel is as wide across each side, the ring between two edges of `d` is the span
    // about its middle, at one edge in place of four.
    if (uneven) {
        let across = axisPixels(derivatives);
        if (width >= max(pixel, max(across.x, across.y))) {
            let shape = min(edgeCoverage(d, pixel), sideCoverage(p, half, across));
            let hole = min(edgeCoverage(d + width, pixel), sideCoverage(p, half - width, across));
            return max(shape - hole, 0.0);
        }
    }
    let drawn = max(width, pixel);
    return edgeCoverage(abs(d + width * 0.5) - drawn * 0.5, pixel) * width / drawn;
}

/// Coverage at `p` of the circle inscribed in the square of half size `half`, an ellipse under
/// the map an oval is drawn with (`RectInstance::disc`).
///
/// The field of an ellipse a pixel or less across says little of how thick it is there: along
/// its long axis the field's gradient points to the far ends. Such a one is drawn by the chords
/// across its thin axis, averaged over the pixel's length along the other, so a tip between two
/// pixel centres is counted. The averaged chord is a span, and one thinner than a pixel is a
/// pixel wide at the share of its thickness, as a band is (`bandCoverage`). The two blend as the
/// ellipse grows from one pixel across to two.
fn discCoverage(p: vec2<f32>, derivatives: ScreenDerivatives, half: vec2<f32>) -> f32 {
    let shape = subpixelShape(p, derivatives, half, roundedBoxArea(half, half.xxxx, false), true);
    let pixel = max(axisPixels(derivatives), vec2<f32>(1e-30));
    let place = p / pixel;
    let across = 2.0 * half / pixel;
    let is_flat = across.y < across.x;
    let thickness = min(across.x, across.y);
    let long_half = 0.5 * max(max(across.x, across.y), 1e-20);
    let chord = thickness * meanDiscChord(
        select(place.y, place.x, is_flat) / long_half,
        0.5 / long_half,
    );
    let drawn = max(chord, 1.0);
    let by_chord = edgeCoverage(abs(select(place.x, place.y, is_flat)) - 0.5 * drawn, 1.0) * chord / drawn;
    let normal = p / max(length(p), 1e-20);
    let by_field = sdfToAlpha(length(p) - half.x, derivatives, normal);
    let coverage = mix(by_field, by_chord, clamp(2.0 - thickness, 0.0, 1.0));
    return mix(coverage, shape.point_coverage, shape.point_weight);
}

/// The mean of `sqrt(1 - x * x)`, the half chord of the unit circle and zero past it, over the
/// span of half length `reach` about `at`.
///
/// The angle between the span's ends comes from their cross and dot products: the difference of
/// two arcsines loses a short span to rounding. A span is held to a thousandth of the radius for
/// the same reason, which an ellipse some thousand pixels long does not show.
fn meanDiscChord(at: f32, reach: f32) -> f32 {
    let span = max(reach, 1e-3);
    let a = clamp(at - span, -1.0, 1.0);
    let b = clamp(at + span, -1.0, 1.0);
    let at_a = sqrt(max(1.0 - a * a, 0.0));
    let at_b = sqrt(max(1.0 - b * b, 0.0));
    let angle = atan2(b * at_a - a * at_b, at_a * at_b + a * b);
    return max(angle + b * at_b - a * at_a, 0.0) / (4.0 * span);
}

/// Coverage at `p` of the box of half size `half` whose corners are circles of the radii `r`,
/// or for a positive `width` of the concentric band that wide inside it (`bandCoverage`). It
/// takes no derivative, `p`'s are `derivatives`, so a shader may evaluate it after its clip.
///
/// A fill thinner than a device pixel covers its area (`subpixelShape`). A band's box is
/// admitted by the recorder only when its two sides stay apart (`bands::band_sides_stay_apart`)
/// and keeps its size.
///
/// `upright` says that a pixel is as wide across each side of the box. A shader of such boxes alone
/// states it as a constant, so that nothing of `sideCoverage` is left in it.
fn roundedBoxCoverage(
    p: vec2<f32>,
    derivatives: ScreenDerivatives,
    half: vec2<f32>,
    r: vec4<f32>,
    width: f32,
    upright: bool,
) -> f32 {
    if (width > 0.0) {
        let dist = sdRoundedBox(p, half, r);
        let normal = sdRoundedBoxNormal(p, half, r);
        let uneven = !upright && isUneven(derivatives);
        return bandCoverage(dist, width, p, half, derivatives, normal, uneven);
    }
    // Radii that reach the middle of both sides leave a circle.
    if (all(r >= vec4<f32>(max(half.x, half.y)))) {
        return discCoverage(p, derivatives, half);
    }
    var shape = subpixelShape(p, derivatives, half, roundedBoxArea(half, r, false), false);
    if (upright) {
        shape.side_coverage = 1.0;
    }
    let dist = sdRoundedBox(p, shape.grown, r);
    let normal = sdRoundedBoxNormal(p, shape.grown, r);
    return subpixelCoverage(shape, sdfToAlpha(dist, derivatives, normal));
}

/// Coverage at `p` of the box of half size `half` whose corners are the
/// ellipses `(rx[i], ry[i])` (`ellipticalRoundedBoxField`), drawn as
/// `subpixelShape` describes where it is thinner than a device pixel. It
/// takes no derivative, `p`'s are `derivatives`, so a shader may evaluate it
/// after its clip.
fn ellipticalRoundedBoxCoverage(
    p: vec2<f32>,
    derivatives: ScreenDerivatives,
    half: vec2<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
) -> f32 {
    let area = 4.0 * half.x * half.y - CIRCLE_CORNER_CUT * dot(rx, ry);
    let shape = subpixelShape(p, derivatives, half, area, false);
    let field = ellipticalRoundedBoxField(p, shape.grown, rx, ry);
    return subpixelCoverage(shape, sdfToAlpha(field.x, derivatives, field.yz));
}
