// Geometry specializations remove unused membership code before driver compilation.
override HAS_PATHS: bool = true;
override HAS_CURVES: bool = true;

struct ClipNode {
    bounds: vec4<f32>,
    radii_x: vec4<f32>,
    radii_y: vec4<f32>,
    inverse: vec4<f32>,
    translation: vec4<f32>,
    flags: vec4<u32>,
    path_range: vec4<u32>,
};
struct MaskMapping {
    attachment_to_root: vec4<f32>,
    translation: vec4<f32>,
    extent_counts: vec4<u32>,
    // Mask pixels resolved at full coverage, two boxes each [x0, x1) x
    // [y0, y1) packed as (x0, y0, x1, y1): every sample passes every node.
    interior: array<vec4<u32>, 2>,
};
@group(0) @binding(0) var<uniform> nodes: array<ClipNode, 64>;
@group(0) @binding(1) var<uniform> edges: array<vec4<f32>, 512>;
@group(0) @binding(2) var<uniform> mapping: MaskMapping;

@vertex fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}
fn root_point(p: vec2<f32>) -> vec2<f32> {
    let q = p + mapping.translation.zw;
    let m = mapping.attachment_to_root;
    return vec2<f32>(m.x*q.x + m.z*q.y, m.y*q.x + m.w*q.y) + mapping.translation.xy;
}
fn node_point(m: vec4<f32>, t: vec2<f32>, root: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(m.x*root.x + m.z*root.y, m.y*root.x + m.w*root.y) + t;
}
fn node_point_idx(idx: u32, root: vec2<f32>) -> vec2<f32> {
    let m = nodes[idx].inverse;
    return vec2<f32>(m.x*root.x + m.z*root.y, m.y*root.x + m.w*root.y) + nodes[idx].translation.xy;
}
fn path_contains_idx(idx: u32, p: vec2<f32>) -> bool {
    // Admission bounds payloads by 2^20 and attachments by 2^14. Two
    // affine mappings then bound p below 2^64; cross products below 2^88,
    // so finite payloads cannot overflow this membership arithmetic.
    let range = nodes[idx].path_range;
    var winding = 0i;
    var parity = false;
    for (var i = 0u; i < range.y; i += 1u) {
        let e = edges[range.x + i];
        let up = e.y <= p.y && e.w > p.y;
        let down = e.w <= p.y && e.y > p.y;
        if (up || down) {
            let cross = (e.z - e.x) * (p.y - e.y) - (p.x - e.x) * (e.w - e.y);
            if ((up && cross > 0.0) || (down && cross < 0.0)) {
                parity = !parity;
                winding += select(-1i, 1i, up);
            }
        }
    }
    return select(winding != 0i, parity, nodes[idx].flags.w == 1u);
}
fn shape_contains_idx(idx: u32, p: vec2<f32>) -> bool {
    let bounds = nodes[idx].bounds;
    let lo = bounds.xy;
    let hi = lo + bounds.zw;
    if (any(p < lo) || any(p >= hi)) { return false; }
    let kind = nodes[idx].flags.x;
    if (!HAS_CURVES || kind == 0u) { return true; }
    let radii_x = nodes[idx].radii_x;
    let radii_y = nodes[idx].radii_y;
    // Evaluate each corner zone: asymmetric radii may extend past the midpoint.
    for (var corner = 0u; corner < 4u; corner += 1u) {
        let right = corner == 1u || corner == 2u;
        let bottom = corner >= 2u;
        let radius = vec2<f32>(radii_x[corner], radii_y[corner]);
        if (any(radius <= vec2<f32>(0.0))) { continue; }
        let center = vec2<f32>(select(lo.x+radius.x, hi.x-radius.x, right), select(lo.y+radius.y, hi.y-radius.y, bottom));
        let delta = vec2<f32>(select(center.x-p.x, p.x-center.x, right), select(center.y-p.y, p.y-center.y, bottom));
        if (all(delta > vec2<f32>(0.0))) {
            let q = delta / radius;
            let q2 = q*q;
            if (select(q2.x+q2.y, dot(q2,q2), kind == 2u) > 1.0) { return false; }
        }
    }
    return true;
}
fn is_active(lo: u32, hi: u32, idx: u32) -> bool {
    if (idx < 32u) {
        return (lo & (1u << idx)) != 0u;
    }
    return (hi & (1u << (idx - 32u))) != 0u;
}
@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) f32 {
    let pixel = floor(position.xy);
    // The host proved every sample of every node agrees here (`MaskInterior`),
    // so full coverage is the answer the samples would give.
    let texel = vec2<u32>(pixel);
    let first = mapping.interior[0];
    let second = mapping.interior[1];
    if ((all(texel >= first.xy) && all(texel < first.zw)) || (all(texel >= second.xy) && all(texel < second.zw))) {
        return 1.0;
    }
    let center = root_point(pixel + vec2<f32>(0.5));
    let node_count = mapping.extent_counts.z;
    let samples = mapping.extent_counts.w;
    let all_hard = samples <= 1u;

    // Pre-pass: classify each node against this pixel's 8x8 sample box.
    // Pixels strictly outside (or inside a subtracted node) return 0.0
    // immediately; strictly satisfied nodes are omitted from the sample loop.
    let r0 = root_point(pixel + vec2<f32>(0.0625, 0.0625));
    let r1 = root_point(pixel + vec2<f32>(0.9375, 0.0625));
    let r2 = root_point(pixel + vec2<f32>(0.0625, 0.9375));
    let r3 = root_point(pixel + vec2<f32>(0.9375, 0.9375));
    var active_lo = 0u;
    var active_hi = 0u;
    var active_count = 0u;
    var single_idx = 0u;

    for (var i = 0u; i < node_count; i += 1u) {
        let flags = nodes[i].flags;
        let subtract = flags.y == 1u;
        let hard = all_hard || flags.z != 0u;
        let kind = flags.x;
        let m = nodes[i].inverse;
        let t = nodes[i].translation.xy;
        let pc = node_point(m, t, center);

        var b_min = pc;
        var b_max = pc;
        if (!hard) {
            // Evaluate all four corners of the 8x8 sample grid directly
            // rather than extrapolating finite differences (which can cancel
            // at large root translations near the 2^20 admission bound).
            let c0 = node_point(m, t, r0);
            let c1 = node_point(m, t, r1);
            let c2 = node_point(m, t, r2);
            let c3 = node_point(m, t, r3);
            let corner_mag = max(max(abs(c0), abs(c1)), max(abs(c2), abs(c3)));
            let xform_mag = abs(m.xy) * abs(center.x) + abs(m.zw) * abs(center.y) + abs(t);
            let eps = max(vec2<f32>(1e-4), (corner_mag + xform_mag) * 1e-4);
            b_min = min(min(c0, c1), min(c2, c3)) - eps;
            b_max = max(max(c0, c1), max(c2, c3)) + eps;
        }

        if (HAS_PATHS && kind == 3u) {
            let range = nodes[i].path_range;
            var winding = 0i;
            var parity = false;
            var crosses = false;
            for (var k = 0u; k < range.y; k += 1u) {
                let e = edges[range.x + k];
                if (!hard) {
                    let e_min = min(e.xy, e.zw);
                    let e_max = max(e.xy, e.zw);
                    if (all(e_max >= b_min) && all(e_min <= b_max)) {
                        let d = e.zw - e.xy;
                        let p_lo = vec2<f32>(select(b_min.x, b_max.x, d.y > 0.0), select(b_min.y, b_max.y, d.x < 0.0));
                        let p_hi = vec2<f32>(select(b_max.x, b_min.x, d.y > 0.0), select(b_max.y, b_min.y, d.x < 0.0));
                        let s_lo = d.x * (p_lo.y - e.y) - (p_lo.x - e.x) * d.y;
                        let s_hi = d.x * (p_hi.y - e.y) - (p_hi.x - e.x) * d.y;
                        if (s_lo <= 0.0 && s_hi >= 0.0) {
                            crosses = true;
                            break;
                        }
                    }
                }
                let up = e.y <= pc.y && e.w > pc.y;
                let down = e.w <= pc.y && e.y > pc.y;
                if (up || down) {
                    let cross = (e.z - e.x) * (pc.y - e.y) - (pc.x - e.x) * (e.w - e.y);
                    if ((up && cross > 0.0) || (down && cross < 0.0)) {
                        parity = !parity;
                        winding += select(-1i, 1i, up);
                    }
                }
            }
            if (!crosses) {
                let hit = select(winding != 0i, parity, flags.w == 1u);
                if (!select(hit, !hit, subtract)) { return 0.0; }
                continue;
            }
        } else {
            if (hard) {
                let hit = shape_contains_idx(i, pc);
                if (!select(hit, !hit, subtract)) { return 0.0; }
                continue;
            }
            let bounds = nodes[i].bounds;
            let lo = bounds.xy;
            let hi = lo + bounds.zw;
            if (any(b_max < lo) || any(b_min >= hi)) {
                if (!subtract) { return 0.0; }
                continue;
            }
            if (all(b_min >= lo) && all(b_max < hi)) {
                if (!HAS_CURVES || kind == 0u) {
                    if (subtract) { return 0.0; }
                    continue;
                }
                let rx = nodes[i].radii_x;
                let ry = nodes[i].radii_y;
                let clear_x = b_min.x >= lo.x + max(rx.x, rx.w) && b_max.x <= hi.x - max(rx.y, rx.z);
                let clear_y = b_min.y >= lo.y + max(ry.x, ry.y) && b_max.y <= hi.y - max(ry.z, ry.w);
                if (clear_x || clear_y) {
                    if (subtract) { return 0.0; }
                    continue;
                }
            }
        }

        active_count += 1u;
        single_idx = i;
        if (i < 32u) {
            active_lo |= (1u << i);
        } else {
            active_hi |= (1u << (i - 32u));
        }
    }

    if (active_count == 0u) {
        return 1.0;
    }

    // Unified 8x8 sample loop: single path-membership call site keeps HLSL/FXC
    // compile time bounded while iterating only active boundary nodes.
    let start_i = select(0u, single_idx, active_count == 1u);
    let end_i = select(node_count, single_idx + 1u, active_count == 1u);
    var covered = 0u;
    for (var s = 0u; s < samples; s += 1u) {
        let sx = s & 7u;
        let sy = s >> 3u;
        let sample = root_point(pixel + (vec2<f32>(f32(sx), f32(sy)) + vec2<f32>(0.5)) / 8.0);
        var inside = true;
        for (var i = start_i; i < end_i; i += 1u) {
            if (active_count > 1u && !is_active(active_lo, active_hi, i)) {
                continue;
            }
            let local = node_point_idx(i, sample);
            var hit = false;
            if (HAS_PATHS && nodes[i].flags.x == 3u) {
                hit = path_contains_idx(i, local);
            } else {
                hit = shape_contains_idx(i, local);
            }
            if (!select(hit, !hit, nodes[i].flags.y == 1u)) {
                inside = false;
                break;
            }
        }
        covered += select(0u, 1u, inside);
    }
    return f32(covered) / f32(samples);
}
