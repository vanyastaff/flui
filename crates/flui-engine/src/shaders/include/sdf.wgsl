// Shared analytic 2D signed-distance fields, outward normals, and L2 screen-space AA.
//
// Prepended to both `include/clip.wgsl` and `include/clip_unclipped.wgsl` in `shaders.rs`
// so every shape, clip, and shadow pipeline evaluates one canonical definition.

const CLIP_KIND_MASK: u32 = 3u;
const CLIP_HARD_BIT: u32 = 4u;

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
/// point. Against the exact distance in `f64`, the point is within 0.03 units
/// of it for semi-axes up to 50:1 and within 0.18 units at 200:1, at every `q`
/// within 12 units of the curve.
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
/// angle: within 0.03 units against the least over every tangent in `f64`,
/// for semi-axes up to 30:1.
fn ellipticalCorner(
    field: vec3<f32>,
    p: vec2<f32>,
    b: vec2<f32>,
    r: vec2<f32>,
    csgn: vec2<f32>,
) -> vec3<f32> {
    let q = csgn * p - b + r;
    var corner = field;
    // A branch on the point's corner: no derivative is taken here, and a
    // point level with no radius box pays nothing.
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

fn sdfToAlpha(dist: f32, p: vec2<f32>, normal: vec2<f32>) -> f32 {
    let slope = vec2<f32>(dot(normal, dpdx(p)), dot(normal, dpdy(p)));
    let edge_width = max(length(slope) * 0.5, 1e-6);
    return 1.0 - smoothstep(-edge_width, edge_width, dist);
}
