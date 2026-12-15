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
/// `q` does not overflow. A shadow's elliptical corner (`effects/shadow.wgsl`) and
/// `ellipticalRoundedBoxField` both evaluate it.
fn ellipseQuadrantField(q: vec2<f32>, r: vec2<f32>) -> vec3<f32> {
    let u = q / r;
    let m = max(u.x, u.y);
    let v = u / m;
    let lv = max(length(v), 1e-20);
    let grad = vec2<f32>(v.x / r.x, v.y / r.y) / lv;
    let grad_len = max(length(grad), 1e-20);
    return vec3<f32>((m * lv - 1.0) / grad_len, grad / grad_len);
}

/// `field` (distance and normal) intersected with the corner whose outward
/// signs are `csgn`, at `p` centred in a box of half size `b`: the corner's
/// ellipse wins where `p` lies in its radius box and is farther outside it. A
/// corner zero on either axis is square and leaves `field` as it is.
fn ellipticalCorner(
    field: vec3<f32>,
    p: vec2<f32>,
    b: vec2<f32>,
    r: vec2<f32>,
    csgn: vec2<f32>,
) -> vec3<f32> {
    let q = csgn * p - b + r;
    let quadrant = ellipseQuadrantField(max(q, vec2<f32>(1e-20)), max(r, vec2<f32>(1e-20)));
    let candidate = vec3<f32>(quadrant.x, quadrant.yz * csgn);
    let in_corner = all(q > vec2<f32>(0.0)) & all(r > vec2<f32>(0.0));
    return select(field, candidate, in_corner & (candidate.x > field.x));
}

/// Distance and unit outward normal `(d, n.x, n.y)` of the box of half size
/// `b` whose corners are the ellipses `(rx[i], ry[i])`, in `[tl, tr, br, bl]`
/// order, at `p` centred in it. Every radius box is consulted, not only the
/// quadrant's, since a corner may reach past the box's midpoint.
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
