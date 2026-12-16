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

fn erf_approx(x: f32) -> f32 {
    let s = sign(x);
    let a = abs(x);
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let poly = t * (0.254829592 +
                    t * (-0.284496736 +
                    t * (1.421413741 +
                    t * (-1.453152027 +
                    t * 1.061405429))));
    return s * (1.0 - poly * exp(-a * a));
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

fn gaussianCoverage(dist_dev: f32, sigma_dev: f32) -> f32 {
    if (sigma_dev <= 1e-5) {
        return 1.0 - smoothstep(-0.5, 0.5, dist_dev);
    }
    if (dist_dev > 3.0 * sigma_dev) {
        return 0.0;
    }
    if (dist_dev < -3.0 * sigma_dev) {
        return 1.0;
    }
    return 0.5 - 0.5 * erf_approx(dist_dev / (sigma_dev * SHADOW_SQRT_2));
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
            let hole_field = shadowShapeDeviceField(
                hole_p,
                inner_b,
                inner_rx,
                inner_ry,
                in.inv_linear,
                is_superellipse,
            );
            let hole_dist_dev = hole_field.x;
            if (sigma_dev <= 1e-5) {
                let hole_cov = 1.0 - smoothstep(-0.5, 0.5, hole_dist_dev);
                let align = clamp(dot(outer_field.yz, hole_field.yz), 0.0, 1.0);
                shadow_alpha = mix(
                    outer_cov * (1.0 - hole_cov),
                    max(outer_cov - hole_cov, 0.0),
                    align,
                );
            } else {
                let inner_lit = gaussianCoverage(hole_dist_dev, sigma_dev);
                shadow_alpha = outer_cov * (1.0 - inner_lit);
            }
        }
    } else {
        let sample_p = inv_m * (in.d_dev - offset_dev);
        let field = shadowShapeDeviceField(
            sample_p,
            in.local_size * 0.5,
            in.outer_radii_x,
            in.outer_radii_y,
            in.inv_linear,
            is_superellipse,
        );
        let blur_alpha = gaussianCoverage(field.x, sigma_dev);
        let shape_alpha = 1.0 - smoothstep(-0.5, 0.5, field.x);
        let mask_style = in.flags & SHADOW_FLAG_MASK_STYLE;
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
