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
    @location(8) blur_and_spread: vec2<f32>,       // [local_blur_sigma, local_spread]
    @location(9) flags_and_pad: vec2<u32>,         // [SHADOW_FLAG_*, _pad]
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

/// Returns `(dist_local, normal_local.x, normal_local.y)` for a 4-corner elliptical
/// rounded box (`is_superellipse == false`) or `n = 4` superellipse (`true`).
fn shadowShapeDistanceAndNormal(
    p: vec2<f32>,
    b: vec2<f32>,
    rx_all: vec4<f32>,
    ry_all: vec4<f32>,
    is_superellipse: bool,
) -> vec3<f32> {
    let rx2 = select(vec2<f32>(rx_all.x, rx_all.w), vec2<f32>(rx_all.y, rx_all.z), p.x > 0.0);
    let ry2 = select(vec2<f32>(ry_all.x, ry_all.w), vec2<f32>(ry_all.y, ry_all.z), p.x > 0.0);
    let raw_rx = select(rx2.x, rx2.y, p.y > 0.0);
    let raw_ry = select(ry2.x, ry2.y, p.y > 0.0);
    let valid_corner = raw_rx > 0.0 && raw_ry > 0.0;
    let rx = select(0.0, raw_rx, valid_corner);
    let ry = select(0.0, raw_ry, valid_corner);

    let ap = abs(p);
    let q = ap - b + vec2<f32>(rx, ry);
    let sgn = select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));

    if (q.x > 0.0 && q.y > 0.0 && valid_corner) {
        let u = vec2<f32>(q.x / rx, q.y / ry);
        let m = max(u.x, u.y);
        let v = u / m;
        if (is_superellipse) {
            let v2 = v * v;
            let norm4 = sqrt(sqrt(v2.x * v2.x + v2.y * v2.y));
            let norm_u = m * norm4;
            let grad = vec2<f32>(v.x * v2.x / rx, v.y * v2.y / ry)
                / max(norm4 * norm4 * norm4, 1e-20);
            let grad_len = max(length(grad), 1e-20);
            return vec3<f32>((norm_u - 1.0) / grad_len, (grad / grad_len) * sgn);
        } else {
            let lv = max(length(v), 1e-20);
            let norm_u = m * lv;
            let grad = vec2<f32>(v.x / rx, v.y / ry) / lv;
            let grad_len = max(length(grad), 1e-20);
            return vec3<f32>((norm_u - 1.0) / grad_len, (grad / grad_len) * sgn);
        }
    }

    let dx = ap.x - b.x;
    let dy = ap.y - b.y;
    if (dx <= 0.0 && dy <= 0.0) {
        let normal = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), dx > dy) * sgn;
        return vec3<f32>(max(dx, dy), normal);
    }

    let ox = max(dx, 0.0);
    let oy = max(dy, 0.0);
    let dist = length(vec2<f32>(ox, oy));
    let side = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), dx > dy);
    let unsigned_n = select(side, vec2<f32>(ox, oy) / max(dist, 1e-20), dist > 0.0);
    return vec3<f32>(dist, unsigned_n * sgn);
}

fn gaussianCoverage(dist_local: f32, px_step: f32, sigma_local: f32) -> f32 {
    if (sigma_local <= 1e-5) {
        let dist_dev = dist_local / px_step;
        return 1.0 - smoothstep(-0.5, 0.5, dist_dev);
    }
    if (dist_local > 3.0 * sigma_local) {
        return 0.0;
    }
    if (dist_local < -3.0 * sigma_local) {
        return 1.0;
    }
    return 0.5 - 0.5 * erf_approx(dist_local / (sigma_local * SHADOW_SQRT_2));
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

    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.d_dev = world_pos - instance.outer_center_and_size.xy;
    out.local_size = instance.outer_center_and_size.zw;
    out.inv_linear = instance.inv_linear;
    out.outer_radii_x = instance.outer_radii_x;
    out.outer_radii_y = instance.outer_radii_y;
    out.inner_and_offset = instance.inner_and_offset;
    out.blur_and_spread = instance.blur_and_spread;
    out.flags = instance.flags_and_pad.x;
    out.shadow_color = instance.shadow_color;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let inv_m = mat2x2<f32>(in.inv_linear.xy, in.inv_linear.zw);
    let is_inset = (in.flags & SHADOW_FLAG_INSET) != 0u;
    let is_superellipse = (in.flags & SHADOW_FLAG_SUPERELLIPSE) != 0u;
    let sigma_local = in.blur_and_spread.x;
    let spread_local = in.blur_and_spread.y;
    let offset_dev = in.inner_and_offset.zw;

    var shadow_alpha: f32;
    if (is_inset) {
        let outer_p = inv_m * in.d_dev;
        let outer_field = shadowShapeDistanceAndNormal(
            outer_p,
            in.local_size * 0.5,
            in.outer_radii_x,
            in.outer_radii_y,
            is_superellipse,
        );
        let outer_slope = vec2<f32>(
            dot(outer_field.yz, in.inv_linear.xy),
            dot(outer_field.yz, in.inv_linear.zw),
        );
        let outer_px_step = max(length(outer_slope), 1e-12);
        let outer_dist_dev = outer_field.x / outer_px_step;
        let outer_cov = 1.0 - smoothstep(-0.5, 0.5, outer_dist_dev);

        let inner_size = in.inner_and_offset.xy;
        if (inner_size.x <= 0.0 || inner_size.y <= 0.0) {
            shadow_alpha = outer_cov;
        } else {
            let inner_b = inner_size * 0.5;
            let inner_rx = select(
                clamp(in.outer_radii_x - vec4<f32>(spread_local), vec4<f32>(0.0), vec4<f32>(inner_b.x)),
                vec4<f32>(0.0),
                in.outer_radii_x <= vec4<f32>(0.0),
            );
            let inner_ry = select(
                clamp(in.outer_radii_y - vec4<f32>(spread_local), vec4<f32>(0.0), vec4<f32>(inner_b.y)),
                vec4<f32>(0.0),
                in.outer_radii_y <= vec4<f32>(0.0),
            );
            let hole_p = inv_m * (in.d_dev - offset_dev);
            let hole_field = shadowShapeDistanceAndNormal(
                hole_p,
                inner_b,
                inner_rx,
                inner_ry,
                is_superellipse,
            );
            let hole_slope = vec2<f32>(
                dot(hole_field.yz, in.inv_linear.xy),
                dot(hole_field.yz, in.inv_linear.zw),
            );
            let hole_px_step = max(length(hole_slope), 1e-12);
            if (sigma_local <= 1e-5) {
                let hole_dist_dev = hole_field.x / hole_px_step;
                let csg_dist_dev = max(outer_dist_dev, -hole_dist_dev);
                shadow_alpha = 1.0 - smoothstep(-0.5, 0.5, csg_dist_dev);
            } else {
                let inner_lit = gaussianCoverage(hole_field.x, hole_px_step, sigma_local);
                shadow_alpha = outer_cov * (1.0 - inner_lit);
            }
        }
    } else {
        let sample_p = inv_m * (in.d_dev - offset_dev);
        let field = shadowShapeDistanceAndNormal(
            sample_p,
            in.local_size * 0.5,
            in.outer_radii_x,
            in.outer_radii_y,
            is_superellipse,
        );
        let slope = vec2<f32>(
            dot(field.yz, in.inv_linear.xy),
            dot(field.yz, in.inv_linear.zw),
        );
        let px_step = max(length(slope), 1e-12);
        shadow_alpha = gaussianCoverage(field.x, px_step, sigma_local);
    }

    return vec4<f32>(
        in.shadow_color.rgb,
        in.shadow_color.a * shadow_alpha * finalClipCoverage(in.clip_position.xy),
    );
}
