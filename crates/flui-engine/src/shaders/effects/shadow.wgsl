// Analytical single-pass shadow shader for rectangles, ovals, rounded rectangles,
// and `n = 4` rounded superellipses (both outer drop shadows and inner inset shadows).
//
// Evaluates per-corner elliptical `(rx, ry)` radii in local shape coordinates through
// the 2x2 inverse linear CTM `inv_linear`, supporting arbitrary rotation, reflection,
// translation, and scale in one instanced pass without offscreen blur targets.
//
// Reached from `DrawOp::Shadow` and `DrawOp::InsetShadow` in `record/batches/paths.rs`.

const SHADOW_SQRT_2: f32 = 1.41421356237;
const SHADOW_FLAG_INSET: u32 = 1u;
const SHADOW_FLAG_SUPERELLIPSE: u32 = 2u;
const SHADOW_FLAG_MASK_SOLID: u32 = 4u;
const SHADOW_FLAG_MASK_OUTER: u32 = 8u;
const SHADOW_FLAG_MASK_INNER: u32 = 12u;
const SHADOW_FLAG_MASK_STYLE: u32 = 12u;

struct VertexInput {
    @location(0) position: vec2<f32>,
}

struct InstanceInput {
    @location(2) bounds: vec4<f32>,                // Expanded device-space quad [x, y, w, h]
    @location(3) outer_center_and_size: vec4<f32>, // [center_dev_x, center_dev_y, local_w, local_h]
    @location(4) inv_linear: vec4<f32>,            // Column-major 2x2 inverse [col0_x, col0_y, col1_x, col1_y]
    @location(5) outer_radii_x: vec4<f32>,         // Local X corner radii [tl, tr, br, bl]
    @location(6) outer_radii_y: vec4<f32>,         // Local Y corner radii [tl, tr, br, bl]
    @location(7) inner_and_offset: vec4<f32>,      // [inner_local_w, inner_local_h, dev_offset_x, dev_offset_y]
    @location(8) blur_and_spread: vec2<f32>,       // [device_blur_sigma, local_spread]
    @location(9) flags_and_depth: vec2<u32>,       // [SHADOW_FLAG_*, early-Z depth bits]
    @location(10) shadow_color: vec4<f32>,         // Linear RGBA
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) d_dev: vec2<f32>,
    @location(1) @interpolate(flat) local_size: vec2<f32>,
    @location(2) @interpolate(flat) inv_linear: vec4<f32>,
    @location(3) @interpolate(flat) outer_radii_x: vec4<f32>,
    @location(4) @interpolate(flat) outer_radii_y: vec4<f32>,
    @location(5) @interpolate(flat) inner_and_offset: vec4<f32>,
    @location(6) @interpolate(flat) blur_and_spread: vec2<f32>,
    @location(7) @interpolate(flat) flags: u32,
    @location(8) @interpolate(flat) shadow_color: vec4<f32>,
}

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

// The blur of a shape is its coverage convolved with an isotropic Gaussian of `sigma` device
// pixels (ADR-0427 §5). It is evaluated in the shape's own axes scaled to device pixels
// (`shadowFrameScale`), where that Gaussian stays isotropic under rotation, reflection and
// per-axis scale. `sd = sigma * sqrt(2)` is the scale every `erf` term takes.

/// `erf` to 2.4e-4, one square root (Vello's and Impeller's `erf7`).
fn erf7(x: f32) -> f32 {
    let y = clamp(x * 1.1283791671, -100.0, 100.0);
    let yy = y * y;
    let z = y + (0.24295 + (0.03395 + 0.0104 * yy) * yy) * (y * yy);
    return z / sqrt(1.0 + z * z);
}

/// Device pixels per local unit across each pair of faces: the distance to a face in device
/// pixels is the local distance times this, under any invertible linear map.
fn shadowFrameScale(inv_linear: vec4<f32>) -> vec2<f32> {
    return vec2<f32>(
        1.0 / max(length(inv_linear.xz), 1e-12),
        1.0 / max(length(inv_linear.yw), 1e-12),
    );
}

/// The exact convolution of the sharp box of half extent `b`: the product of its two edges'
/// one-dimensional profiles.
fn blurredRectCoverage(p: vec2<f32>, b: vec2<f32>, sd: f32) -> f32 {
    let along_x = erf7((b.x - p.x) / sd) + erf7((b.x + p.x) / sd);
    let along_y = erf7((b.y - p.y) / sd) + erf7((b.y + p.y) / sd);
    return 0.25 * along_x * along_y;
}

/// Levien's blurred rounded box ("Blurred rounded rectangles", 2020) with Vello's parameters
/// (`blurred_rounded_rect.wesl`, as Impeller's `rrect_blur.frag`): the shortest side's slab
/// `erf((min_edge + d) / sd) - erf(d / sd)` over a power distance `d` whose level sets round
/// the corner by `r1`, scaled by the long side's profile; `q = abs(p)`. Their pull of the long
/// side is left out: under `blurredBoxCoverage`'s ratio it moves no result by a tenth of a
/// level, and without it the formula is symmetric in its axes, so a quarter turn of the shape
/// turns its shadow (Impeller's sign of that pull breaks it: flutter#192189). A superellipse
/// corner raises the exponent toward its own 4 as the radius outgrows the blur and removes a
/// third of a circular corner's area.
fn levienBoxCoverage(
    q: vec2<f32>,
    b: vec2<f32>,
    r: f32,
    r_scale: f32,
    sd: f32,
    is_superellipse: bool,
) -> f32 {
    let r_max = min(b.x, b.y);
    let r0 = min(length(vec2<f32>(r, 1.15 * sd)), r_max);
    let r1 = min(length(vec2<f32>(r, 2.0 * sd)), r_max);
    var exponent = 2.0 * r1 / max(r0, 1e-12);
    var corner_cut = 0.5;
    if (is_superellipse) {
        exponent += 2.0 * r * r / (r * r + 4.0 * sd * sd);
        corner_cut = 0.17;
    }
    let adj = q - (b - vec2<f32>(r1));
    var d_pos = max(max(adj.x, adj.y), 0.0);
    if (adj.x > 0.0 && adj.y > 0.0) {
        let hi = max(adj.x, adj.y);
        let lo = min(adj.x, adj.y);
        d_pos = hi * pow(1.0 + pow(lo / hi, exponent), 1.0 / exponent);
    }
    let d = d_pos + min(max(adj.x, adj.y), 0.0) - r1;
    let scale = 0.5 * erf7((max(b.x, b.y) - 0.5 * corner_cut * r_scale) / sd);
    return scale * (erf7((2.0 * r_max + d) / sd) - erf7(d / sd));
}

/// How far a corner's arc lies inside its side on the row `from_edge` in from the corner's top or
/// bottom edge (zero past the corner's band). A corner may reach past the middle of its side
/// when the corner beside it is smaller; the two bands never overlap (`RRect::normalized`).
fn cornerArcInset(from_edge: f32, rx: f32, ry: f32, is_superellipse: bool) -> f32 {
    if (rx <= 0.0 || ry <= 0.0 || from_edge >= ry) {
        return 0.0;
    }
    let t = clamp(1.0 - from_edge / ry, 0.0, 1.0);
    var k: f32;
    if (is_superellipse) {
        k = sqrt(sqrt(max(1.0 - t * t * t * t, 0.0)));
    } else {
        k = sqrt(max(1.0 - t * t, 0.0));
    }
    return rx * (1.0 - k);
}

/// The convolution integrated row by row (Evan Wallace's "fast rounded rectangle shadows"):
/// exact along the long side, eight midpoint rows across the short one within three sigma.
/// It takes the corners Levien's formula has no form for: elliptical radii, ovals, and a corner
/// past the short half side.
fn rowIntegratedCoverage(
    p_in: vec2<f32>,
    b_in: vec2<f32>,
    rx_in: vec4<f32>,
    ry_in: vec4<f32>,
    sigma: f32,
    is_superellipse: bool,
) -> f32 {
    var p = p_in;
    var b = b_in;
    var rx = rx_in;
    var ry = ry_in;
    // Rows run along the longer side, so a turned shape samples the same rows.
    let sum_rx = rx.x + rx.y + rx.z + rx.w;
    let sum_ry = ry.x + ry.y + ry.z + ry.w;
    if (b.y > b.x || (b.y == b.x && sum_ry > sum_rx)) {
        p = p_in.yx;
        b = b_in.yx;
        rx = vec4<f32>(ry_in.x, ry_in.w, ry_in.z, ry_in.y);
        ry = vec4<f32>(rx_in.x, rx_in.w, rx_in.z, rx_in.y);
    }
    let lo = max(p.y - 3.0 * sigma, -b.y);
    let hi = min(p.y + 3.0 * sigma, b.y);
    if (hi <= lo) {
        return 0.0;
    }
    let sd = sigma * SHADOW_SQRT_2;
    let step = (hi - lo) / 8.0;
    var sum = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let y = lo + (f32(i) + 0.5) * step;
        let from_top = y + b.y;
        let from_bottom = b.y - y;
        let right = b.x - max(
            cornerArcInset(from_top, rx.y, ry.y, is_superellipse),
            cornerArcInset(from_bottom, rx.z, ry.z, is_superellipse),
        );
        let left = b.x - max(
            cornerArcInset(from_top, rx.x, ry.x, is_superellipse),
            cornerArcInset(from_bottom, rx.w, ry.w, is_superellipse),
        );
        let row = 0.5 * (erf7((right - p.x) / sd) + erf7((left + p.x) / sd));
        let dy = (y - p.y) / sigma;
        sum += row * exp(-0.5 * dy * dy);
    }
    // 1 / sqrt(2 pi)
    return sum * step * 0.3989422804 / sigma;
}

/// Coverage of the box `b` with corner radii `rx`, `ry` (`[tl, tr, br, bl]`) at `p`, blurred
/// by `sigma`; all in device pixels of the shape's axes. A sharp box is exact; circular
/// corners correct it by the fraction Levien's formula says their rounding removes, so the
/// result is continuous as a radius leaves zero; any other corner integrates rows.
fn blurredBoxCoverage(
    p: vec2<f32>,
    b: vec2<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
    sigma: f32,
    is_superellipse: bool,
) -> f32 {
    let sd = sigma * SHADOW_SQRT_2;
    if (all(rx <= vec4<f32>(0.0)) || all(ry <= vec4<f32>(0.0))) {
        return blurredRectCoverage(p, b, sd);
    }
    // Levien's formula takes one corner a quadrant: a corner past the short half side (its
    // neighbour smaller) reaches into the next quadrant, which only the rows follow.
    let r_short = min(b.x, b.y) * (1.0 + 1e-3);
    let circular = abs(rx - ry) <= 1e-3 * max(max(rx, ry), vec4<f32>(1.0));
    let within_quadrant = max(rx, ry) <= vec4<f32>(r_short);
    if (!all(circular) || !all(within_quadrant)) {
        return rowIntegratedCoverage(p, b, rx, ry, sigma, is_superellipse);
    }
    let sharp = blurredRectCoverage(p, b, sd);
    let r_all = 0.5 * (rx + ry);
    let r_scale = 0.25 * (r_all.x + r_all.y + r_all.z + r_all.w);
    let r = select(
        select(r_all.w, r_all.z, p.x >= 0.0),
        select(r_all.x, r_all.y, p.x >= 0.0),
        p.y < 0.0,
    );
    let q = abs(p);
    let rounded = levienBoxCoverage(q, b, r, r_scale, sd, is_superellipse);
    let square = levienBoxCoverage(q, b, 0.0, 0.0, sd, false);
    if (square <= 1e-6) {
        return rounded;
    }
    return sharp * min(rounded / square, 1.0);
}

/// Evaluates one active corner zone (`csgn` in `{(-1,-1), (1,-1), (1,1), (-1,1)}`),
/// updating `cur = (dist_dev, dev_normal.x, dev_normal.y)` with `max` over the CSG
/// intersection `Box ∩ Corner_0 ∩ Corner_1 ∩ Corner_2 ∩ Corner_3`.
fn evalShadowCorner(
    p: vec2<f32>,
    b: vec2<f32>,
    rx: f32,
    ry: f32,
    csgn: vec2<f32>,
    inv_linear: vec4<f32>,
    is_superellipse: bool,
    cur: vec3<f32>,
) -> vec3<f32> {
    if (rx <= 0.0 || ry <= 0.0) {
        return cur;
    }
    let q = csgn * p - b + vec2<f32>(rx, ry);
    if (q.x <= 0.0 || q.y <= 0.0) {
        return cur;
    }
    var d_local: f32;
    var n_local: vec2<f32>;
    if (is_superellipse) {
        let u = vec2<f32>(q.x / rx, q.y / ry);
        let m = max(u.x, u.y);
        let v = u / m;
        let v2 = v * v;
        let norm4 = sqrt(sqrt(v2.x * v2.x + v2.y * v2.y));
        let norm_u = m * norm4;
        let grad = vec2<f32>(v.x * v2.x / rx, v.y * v2.y / ry)
            / max(norm4 * norm4 * norm4, 1e-20);
        let grad_len = max(length(grad), 1e-20);
        d_local = (norm_u - 1.0) / grad_len;
        n_local = (grad / grad_len) * csgn;
    } else {
        let field = ellipseQuadrantField(q, vec2<f32>(rx, ry));
        d_local = field.x;
        n_local = field.yz * csgn;
    }
    let slope = vec2<f32>(
        dot(n_local, inv_linear.xy),
        dot(n_local, inv_linear.zw),
    );
    let px_step = max(length(slope), 1e-12);
    let d_dev = d_local / px_step;
    if (d_dev > cur.x) {
        return vec3<f32>(d_dev, slope / px_step);
    }
    return cur;
}

/// Returns `(dist_dev, dev_normal.x, dev_normal.y)` in device pixels for a 4-corner
/// elliptical rounded box (`is_superellipse == false`) or `n = 4` superellipse (`true`).
///
/// Face distances are converted to device pixels before choosing the active face so
/// anisotropic scales (`scale(sx, sy)`) never produce a penumbra seam, and corners are
/// matched by their normalized radius zones (`RRect::contains`) rather than the midpoint.
fn shadowShapeDeviceField(
    p: vec2<f32>,
    b: vec2<f32>,
    rx_all: vec4<f32>,
    ry_all: vec4<f32>,
    inv_linear: vec4<f32>,
    is_superellipse: bool,
) -> vec3<f32> {
    let ap = abs(p);
    let sgn = select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    let dx = ap.x - b.x;
    let dy = ap.y - b.y;

    let slope_x = sgn.x * vec2<f32>(inv_linear.x, inv_linear.z);
    let slope_y = sgn.y * vec2<f32>(inv_linear.y, inv_linear.w);
    let step_x = max(length(slope_x), 1e-12);
    let step_y = max(length(slope_y), 1e-12);
    let dx_dev = dx / step_x;
    let dy_dev = dy / step_y;
    let n_dev_x = slope_x / step_x;
    let n_dev_y = slope_y / step_y;

    var field: vec3<f32>;
    if (dx > 0.0 && dy > 0.0) {
        let inv_det = inv_linear.x * inv_linear.w - inv_linear.y * inv_linear.z;
        if (abs(inv_det) > 1e-20) {
            let delta_local = vec2<f32>(dx * sgn.x, dy * sgn.y);
            let delta_dev = vec2<f32>(
                inv_linear.w * delta_local.x - inv_linear.z * delta_local.y,
                -inv_linear.y * delta_local.x + inv_linear.x * delta_local.y,
            ) / inv_det;
            let dist_dev = length(delta_dev);
            field = vec3<f32>(dist_dev, delta_dev / max(dist_dev, 1e-12));
        } else {
            let pick_x = dx_dev > dy_dev;
            field = vec3<f32>(select(dy_dev, dx_dev, pick_x), select(n_dev_y, n_dev_x, pick_x));
        }
    } else {
        let pick_x = dx_dev > dy_dev;
        field = vec3<f32>(select(dy_dev, dx_dev, pick_x), select(n_dev_y, n_dev_x, pick_x));
    }

    field = evalShadowCorner(p, b, rx_all.x, ry_all.x, vec2<f32>(-1.0, -1.0), inv_linear, is_superellipse, field);
    field = evalShadowCorner(p, b, rx_all.y, ry_all.y, vec2<f32>(1.0, -1.0), inv_linear, is_superellipse, field);
    field = evalShadowCorner(p, b, rx_all.z, ry_all.z, vec2<f32>(1.0, 1.0), inv_linear, is_superellipse, field);
    field = evalShadowCorner(p, b, rx_all.w, ry_all.w, vec2<f32>(-1.0, 1.0), inv_linear, is_superellipse, field);
    return field;
}

@vertex
fn vs_main(
    vertex: VertexInput,
    instance: InstanceInput,
) -> VertexOutput {
    var out: VertexOutput;

    let world_pos = vertex.position * instance.bounds.zw + instance.bounds.xy;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    // Zero bits are depth 0.0; only an early-Z pass sets them (ADR-0427 §3).
    out.clip_position = vec4<f32>(clip_x, clip_y, bitcast<f32>(instance.flags_and_depth.y), 1.0);
    out.d_dev = world_pos - instance.outer_center_and_size.xy;
    out.local_size = instance.outer_center_and_size.zw;
    out.inv_linear = instance.inv_linear;
    out.outer_radii_x = instance.outer_radii_x;
    out.outer_radii_y = instance.outer_radii_y;
    out.inner_and_offset = instance.inner_and_offset;
    out.blur_and_spread = instance.blur_and_spread;
    out.flags = instance.flags_and_depth.x;
    out.shadow_color = instance.shadow_color;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let inv_m = mat2x2<f32>(in.inv_linear.xy, in.inv_linear.zw);
    let is_inset = (in.flags & SHADOW_FLAG_INSET) != 0u;
    let is_superellipse = (in.flags & SHADOW_FLAG_SUPERELLIPSE) != 0u;
    let sigma_dev = in.blur_and_spread.x;
    let spread_local = in.blur_and_spread.y;
    let offset_dev = in.inner_and_offset.zw;

    var shadow_alpha: f32;
    if (is_inset) {
        let outer_p = inv_m * in.d_dev;
        let outer_field = shadowShapeDeviceField(
            outer_p,
            in.local_size * 0.5,
            in.outer_radii_x,
            in.outer_radii_y,
            in.inv_linear,
            is_superellipse,
        );
        let outer_dist_dev = outer_field.x;
        let outer_cov = 1.0 - smoothstep(-0.5, 0.5, outer_dist_dev);

        let inner_size = in.inner_and_offset.xy;
        if (inner_size.x <= 0.0 || inner_size.y <= 0.0) {
            shadow_alpha = outer_cov;
        } else {
            let inner_b = inner_size * 0.5;
            let raw_irx = select(
                max(in.outer_radii_x - vec4<f32>(spread_local), vec4<f32>(0.0)),
                vec4<f32>(0.0),
                in.outer_radii_x <= vec4<f32>(0.0),
            );
            let raw_iry = select(
                max(in.outer_radii_y - vec4<f32>(spread_local), vec4<f32>(0.0)),
                vec4<f32>(0.0),
                in.outer_radii_y <= vec4<f32>(0.0),
            );
            let max_sum = max(
                max(
                    (raw_irx.x + raw_irx.y) / max(inner_size.x, 1e-12),
                    (raw_irx.w + raw_irx.z) / max(inner_size.x, 1e-12),
                ),
                max(
                    (raw_iry.x + raw_iry.w) / max(inner_size.y, 1e-12),
                    (raw_iry.y + raw_iry.z) / max(inner_size.y, 1e-12),
                ),
            );
            let fit = min(1.0, 1.0 / max(max_sum, 1e-12));
            let inner_rx = raw_irx * fit;
            let inner_ry = raw_iry * fit;

            let hole_p = inv_m * (in.d_dev - offset_dev);
            if (sigma_dev <= 1e-5) {
                let hole_field = shadowShapeDeviceField(
                    hole_p,
                    inner_b,
                    inner_rx,
                    inner_ry,
                    in.inv_linear,
                    is_superellipse,
                );
                let hole_cov = 1.0 - smoothstep(-0.5, 0.5, hole_field.x);
                let align = clamp(dot(outer_field.yz, hole_field.yz), 0.0, 1.0);
                shadow_alpha = mix(
                    outer_cov * (1.0 - hole_cov),
                    max(outer_cov - hole_cov, 0.0),
                    align,
                );
            } else {
                let frame = shadowFrameScale(in.inv_linear);
                let inner_lit = blurredBoxCoverage(
                    hole_p * frame,
                    inner_b * frame,
                    inner_rx * frame.x,
                    inner_ry * frame.y,
                    sigma_dev,
                    is_superellipse,
                );
                shadow_alpha = outer_cov * (1.0 - inner_lit);
            }
        }
    } else {
        let sample_p = inv_m * (in.d_dev - offset_dev);
        let mask_style = in.flags & SHADOW_FLAG_MASK_STYLE;
        // The distance field draws the shape's own anti-aliased edge: the hard shadow and
        // every mask style but the plain blur.
        var shape_alpha = 0.0;
        if (sigma_dev <= 1e-5 || mask_style != 0u) {
            let field = shadowShapeDeviceField(
                sample_p,
                in.local_size * 0.5,
                in.outer_radii_x,
                in.outer_radii_y,
                in.inv_linear,
                is_superellipse,
            );
            shape_alpha = 1.0 - smoothstep(-0.5, 0.5, field.x);
        }
        var blur_alpha = shape_alpha;
        if (sigma_dev > 1e-5) {
            let frame = shadowFrameScale(in.inv_linear);
            blur_alpha = blurredBoxCoverage(
                sample_p * frame,
                in.local_size * 0.5 * frame,
                in.outer_radii_x * frame.x,
                in.outer_radii_y * frame.y,
                sigma_dev,
                is_superellipse,
            );
        }
        if (mask_style == SHADOW_FLAG_MASK_SOLID) {
            shadow_alpha = shape_alpha + blur_alpha * (1.0 - shape_alpha);
        } else if (mask_style == SHADOW_FLAG_MASK_OUTER) {
            shadow_alpha = blur_alpha * (1.0 - shape_alpha);
        } else if (mask_style == SHADOW_FLAG_MASK_INNER) {
            shadow_alpha = blur_alpha * shape_alpha;
        } else {
            shadow_alpha = blur_alpha;
        }
    }

    return vec4<f32>(
        in.shadow_color.rgb,
        in.shadow_color.a * shadow_alpha * finalClipCoverage(in.clip_position.xy),
    );
}
