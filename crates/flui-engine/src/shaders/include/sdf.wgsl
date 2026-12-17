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

/// Local units per device pixel along `normal` at `p`: the length of the
/// screen gradient of a distance whose gradient is `normal`.
fn normalPixel(p: vec2<f32>, normal: vec2<f32>) -> f32 {
    return length(vec2<f32>(dot(normal, dpdx(p)), dot(normal, dpdy(p))));
}

/// The smoothstep edge one device pixel (`pixel` local units) wide, centred
/// on `dist = 0`: 1 inside, 0 outside.
fn edgeCoverage(dist: f32, pixel: f32) -> f32 {
    let edge_width = max(pixel * 0.5, 1e-6);
    return 1.0 - smoothstep(-edge_width, edge_width, dist);
}

fn sdfToAlpha(dist: f32, p: vec2<f32>, normal: vec2<f32>) -> f32 {
    return edgeCoverage(dist, normalPixel(p, normal));
}

/// The coverage `s` device pixels from its centre line of a band one device
/// pixel wide between two `edgeCoverage` edges. Its samples at whole-pixel
/// steps sum to one at every phase (`pixelTent(s) + pixelTent(1 - s) = 1`), so
/// a shape drawn one pixel wide and scaled by its width covers its area.
fn pixelTent(s: f32) -> f32 {
    return 1.0 - smoothstep(0.0, 1.0, abs(s));
}

/// The part of an `r` by `r` corner square a circular corner of radius `r`
/// cuts away, over `r * r`: `1 - pi / 4`.
const CIRCLE_CORNER_CUT: f32 = 0.21460184;
/// The part an `n = 4` corner of `sdRoundedSuperellipse` cuts away, over
/// `r * r`: `1 - gamma(5/4)^2 / gamma(3/2)`.
const SQUIRCLE_CORNER_CUT: f32 = 0.07296272;
/// The area of the unit disc a circle instance draws in its unit coordinates.
const UNIT_DISC_AREA: f32 = 3.14159265;

/// How a shape centred at the origin of `p`, of half size `half` along `p`'s
/// axes and of area `area` in `p`'s units, is drawn where it is thinner than
/// one device pixel, so that it covers its area at every phase and not the
/// half a smoothstep edge gives at its centre line. `subpixelShape` measures
/// it; `subpixelCoverage` applies it to the coverage of its field.
struct SubpixelShape {
    /// The half size the shape's field is evaluated at: each axis across which
    /// the shape is thinner than one device pixel grows to one pixel about the
    /// centre, the others keep their half size.
    grown: vec2<f32>,
    /// The shape's area over the grown shape's, the factor the grown field's
    /// coverage takes; exactly 1 when no axis grew.
    scale: f32,
    /// The coverage of the shape as a point of its area at its centre, spread
    /// by `pixelTent` along each device axis. Unlike a field one pixel across,
    /// whose round or square ends alias against the pixel grid, its samples
    /// sum to the area at every phase.
    point_coverage: f32,
    /// How far the shape is drawn as its `point_coverage`: 1 while it is under
    /// one device pixel across both axes, falling to 0 at two pixels across
    /// its longer one.
    point_weight: f32,
}

/// Measures the shape `SubpixelShape` describes. The edges `p.x = ±half.x`
/// lie `2 * half.x / |grad p.x|` device pixels apart under any affine map, so
/// the shape's own axes measure it whatever the rotation, skew or scale. A
/// circle is the unit box of its unit coordinates; its grown axes make an
/// ellipse.
fn subpixelShape(p: vec2<f32>, half: vec2<f32>, area: f32) -> SubpixelShape {
    let jx = dpdx(p);
    let jy = dpdy(p);
    let pixel = vec2<f32>(length(vec2<f32>(jx.x, jy.x)), length(vec2<f32>(jx.y, jy.y)));
    var shape: SubpixelShape;
    shape.grown = max(half, 0.5 * pixel);
    let ratio = half / max(shape.grown, vec2<f32>(1e-30));
    shape.scale = ratio.x * ratio.y;
    // `p` is `J * (fragment - centre)` in device pixels, `J`'s columns `jx`
    // and `jy`: its inverse gives the fragment's device offset from the
    // centre, and `1 / |det J|` the device area of a unit of `p`'s area.
    let det = jx.x * jy.y - jy.x * jx.y;
    let inv_det = 1.0 / select(det, 1e-30, abs(det) < 1e-30);
    let offset = vec2<f32>(jy.y * p.x - jy.x * p.y, jx.x * p.y - jx.y * p.x) * inv_det;
    shape.point_coverage = area * abs(inv_det) * pixelTent(offset.x) * pixelTent(offset.y);
    let extent = 2.0 * half / max(pixel, vec2<f32>(1e-30));
    shape.point_weight = clamp(2.0 - max(extent.x, extent.y), 0.0, 1.0);
    return shape;
}

/// The coverage `shape` draws from `coverage`, its field's coverage at
/// `shape.grown`: scaled to its area, blended toward its point coverage as it
/// shrinks below two device pixels. A shape two device pixels across its
/// longer axis and one across its shorter draws `coverage` exactly.
fn subpixelCoverage(shape: SubpixelShape, coverage: f32) -> f32 {
    let grown = coverage * shape.scale;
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
/// that pixel, so it covers its area (`pixelTent`). A band at least one device
/// pixel wide is the `concentricBand` of `d`.
fn bandCoverage(d: f32, width: f32, p: vec2<f32>, normal: vec2<f32>) -> f32 {
    let pixel = normalPixel(p, normal);
    let band = width > 0.0;
    let drawn = max(width, pixel);
    let ink = select(d, abs(d + width * 0.5) - drawn * 0.5, band);
    return edgeCoverage(ink, pixel) * select(1.0, width / drawn, band);
}

/// Coverage at `unit` of the unit circle a circle instance draws: `d` is
/// `|unit| - 1`, the exact distance in unit space, and the L2 screen gradient
/// of `d` sets the edge one device pixel wide under any affine map. Where the
/// oval is thinner than a device pixel it is drawn as `subpixelShape`
/// describes; its grown axes make an ellipse in unit space.
fn ovalCoverage(unit: vec2<f32>) -> f32 {
    let shape = subpixelShape(unit, vec2<f32>(1.0), UNIT_DISC_AREA);
    let d = length(unit / shape.grown) - 1.0;
    let aa = max(length(vec2<f32>(dpdx(d), dpdy(d))) * 0.5, 1e-6);
    return subpixelCoverage(shape, 1.0 - smoothstep(-aa, aa, d));
}

/// Coverage at `p` of the box of half size `half` whose corners are the
/// ellipses `(rx[i], ry[i])` (`ellipticalRoundedBoxField`), drawn as
/// `subpixelShape` describes where it is thinner than a device pixel.
fn ellipticalRoundedBoxCoverage(
    p: vec2<f32>,
    half: vec2<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
) -> f32 {
    let area = 4.0 * half.x * half.y - CIRCLE_CORNER_CUT * dot(rx, ry);
    let shape = subpixelShape(p, half, area);
    let field = ellipticalRoundedBoxField(p, shape.grown, rx, ry);
    return subpixelCoverage(shape, sdfToAlpha(field.x, p, field.yz));
}
