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
fn node_point_idx(idx: u32, root: vec2<f32>) -> vec2<f32> {
    let m = nodes[idx].inverse;
    return vec2<f32>(m.x*root.x + m.z*root.y, m.y*root.x + m.w*root.y) + nodes[idx].translation.xy;
}
// A rectangle, rounded rectangle or rounded superellipse, read from its node
// before its samples: a load from the `nodes` array at an index the shader computes
// is slow on some devices, and 64 samples would repeat it.
struct Shape {
    lo: vec2<f32>,
    hi: vec2<f32>,
    // For each corner (top left, top right, bottom right, bottom left): the
    // centre of its curve and one over its radii, zero for a square corner,
    // which leaves no point past the curve.
    center_x: vec4<f32>,
    center_y: vec4<f32>,
    per_x: vec4<f32>,
    per_y: vec4<f32>,
    superellipse: bool,
};
fn load_shape(i: u32) -> Shape {
    let bounds = nodes[i].bounds;
    let radii_x = nodes[i].radii_x;
    let radii_y = nodes[i].radii_y;
    let lo = bounds.xy;
    let hi = lo + bounds.zw;
    let kind = nodes[i].flags.x;
    let curved = (radii_x > vec4<f32>(0.0)) & (radii_y > vec4<f32>(0.0)) & vec4<bool>(kind != 0u);
    let one = vec4<f32>(1.0);
    return Shape(
        lo,
        hi,
        vec4<f32>(lo.x, hi.x, hi.x, lo.x) - radii_x * TOWARDS_X,
        vec4<f32>(lo.y, lo.y, hi.y, hi.y) - radii_y * TOWARDS_Y,
        select(vec4<f32>(0.0), one / select(one, radii_x, curved), curved),
        select(vec4<f32>(0.0), one / select(one, radii_y, curved), curved),
        kind == 2u,
    );
}
// The way from the middle of a box to each of its corners.
const TOWARDS_X = vec4<f32>(-1.0, 1.0, 1.0, -1.0);
const TOWARDS_Y = vec4<f32>(-1.0, -1.0, 1.0, 1.0);
// Whether a point lies past the curve of a corner, `x` and `y` being how far
// it lies past the centre of each corner's curve, towards the corner.
fn past_a_curve(shape: Shape, x: vec4<f32>, y: vec4<f32>) -> bool {
    let qx = max(x, vec4<f32>(0.0)) * shape.per_x;
    let qy = max(y, vec4<f32>(0.0)) * shape.per_y;
    let x2 = qx * qx;
    let y2 = qy * qy;
    let norm = select(x2 + y2, x2 * x2 + y2 * y2, shape.superellipse);
    // Both distances are positive in a corner's zone alone.
    return any((norm > vec4<f32>(1.0)) & (qx > vec4<f32>(0.0)) & (qy > vec4<f32>(0.0)));
}
fn shape_contains(shape: Shape, p: vec2<f32>) -> bool {
    if (any(p < shape.lo) || any(p >= shape.hi)) { return false; }
    if (!HAS_CURVES) { return true; }
    let x = (vec4<f32>(p.x) - shape.center_x) * TOWARDS_X;
    let y = (vec4<f32>(p.y) - shape.center_y) * TOWARDS_Y;
    return !past_a_curve(shape, x, y);
}
const OUTSIDE = 0u;
const INSIDE = 1u;
const ACROSS = 2u;
// Where the points of the box around `p` lie, `reach` its half extents. Every
// shape is convex, so a box whose far corner is inside a curve is inside it,
// and one whose near corner is past the curve is past it.
fn place_box(shape: Shape, p: vec2<f32>, reach: vec2<f32>) -> u32 {
    if (any(p + reach < shape.lo) || any(p - reach >= shape.hi)) { return OUTSIDE; }
    var inside = all(p - reach >= shape.lo) && all(p + reach < shape.hi);
    if (HAS_CURVES) {
        let x = (vec4<f32>(p.x) - shape.center_x) * TOWARDS_X;
        let y = (vec4<f32>(p.y) - shape.center_y) * TOWARDS_Y;
        if (past_a_curve(shape, x - reach.x, y - reach.y)) { return OUTSIDE; }
        inside = inside && !past_a_curve(shape, x + reach.x, y + reach.y);
    }
    return select(ACROSS, INSIDE, inside);
}
fn path_contains(range: vec2<u32>, even_odd: bool, p: vec2<f32>) -> bool {
    // Admission bounds payloads by 2^20 and attachments by 2^14. Two
    // affine mappings then bound p below 2^64; cross products below 2^88,
    // so finite payloads cannot overflow this membership arithmetic.
    var winding = 0i;
    for (var i = 0u; i < range.y; i += 1u) {
        winding += edge_winding(edges[range.x + i], p);
    }
    return winding_contains(even_odd, winding);
}
// What an edge adds to the winding number of `p`: a ray along +x meets an
// edge whose `y` grows (1) or falls (-1). Its interval of `y` is half open, so
// a vertex counts once and a level edge never.
fn edge_winding(e: vec4<f32>, p: vec2<f32>) -> i32 {
    let grows = e.y <= p.y && e.w > p.y;
    let falls = e.w <= p.y && e.y > p.y;
    if (!grows && !falls) { return 0i; }
    let cross = (e.z - e.x) * (p.y - e.y) - (p.x - e.x) * (e.w - e.y);
    if (grows) { return select(0i, 1i, cross > 0.0); }
    return select(0i, -1i, cross < 0.0);
}
fn winding_contains(even_odd: bool, winding: i32) -> bool {
    return select(winding != 0i, (winding & 1i) != 0i, even_odd);
}
// Whether an edge meets the box around `p`, `reach` its half extents.
fn edge_crosses(e: vec4<f32>, p: vec2<f32>, reach: vec2<f32>) -> bool {
    if (any(max(e.xy, e.zw) < p - reach) || any(min(e.xy, e.zw) > p + reach)) { return false; }
    let d = e.zw - e.xy;
    let side = d.x * (p.y - e.y) - (p.x - e.x) * d.y;
    return abs(side) <= abs(d.x) * reach.y + abs(d.y) * reach.x;
}
// The step from one sample to the next in the space of a node, along a row of
// the grid (xy) and along a column (zw).
fn sample_step(idx: u32) -> vec4<f32> {
    let m = nodes[idx].inverse;
    let r = mapping.attachment_to_root * 0.125;
    return vec4<f32>(m.x*r.x + m.z*r.y, m.y*r.x + m.w*r.y, m.x*r.z + m.z*r.w, m.y*r.z + m.w*r.w);
}
fn has_bit(bits: vec2<u32>, idx: u32) -> bool {
    return (select(bits.y, bits.x, idx < 32u) & (1u << (idx & 31u))) != 0u;
}
fn bit(idx: u32) -> vec2<u32> {
    let bit = 1u << (idx & 31u);
    return select(vec2<u32>(0u, bit), vec2<u32>(bit, 0u), idx < 32u);
}
fn count_bits(word: u32) -> u32 {
    let pairs = word - ((word >> 1u) & 0x55555555u);
    let nibbles = (pairs & 0x33333333u) + ((pairs >> 2u) & 0x33333333u);
    return (((nibbles + (nibbles >> 4u)) & 0x0f0f0f0fu) * 0x01010101u) >> 24u;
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
    let root_terms = abs(mapping.attachment_to_root.xy) * (position.x + abs(mapping.translation.z))
        + abs(mapping.attachment_to_root.zw) * (position.y + abs(mapping.translation.w))
        + abs(mapping.translation.xy);
    let node_count = mapping.extent_counts.z;
    let all_hard = mapping.extent_counts.w <= 1u;

    // Each node against the box of the pixel's samples, its own space's. A
    // pixel wholly outside one (or inside a subtracted one) is 0 at once, and
    // one whose edge misses the box leaves the samples as they are.
    var across = vec2<u32>(0u);
    for (var i = 0u; i < node_count; i += 1u) {
        let flags = nodes[i].flags;
        let subtract = flags.y == 1u;
        let p = node_point_idx(i, center);
        let hard = all_hard || flags.z != 0u;
        // The outer samples lie 3.5 steps from the centre, where a hard node
        // is asked. The box is widened by 64 units in the last place of the
        // terms its points are added up from, several times what they round by.
        let step = abs(sample_step(i));
        let m = abs(nodes[i].inverse);
        let terms = m.xy * root_terms.x + m.zw * root_terms.y + abs(nodes[i].translation.xy);
        let reach = 3.5 * (step.xy + step.zw) + terms * (1.0 / 262144.0);
        var place = ACROSS;
        if (HAS_PATHS && flags.x == 3u) {
            let range = nodes[i].path_range;
            var winding = 0i;
            var crosses = false;
            for (var k = 0u; k < range.y; k += 1u) {
                let e = edges[range.x + k];
                if (!hard && edge_crosses(e, p, reach)) {
                    crosses = true;
                    break;
                }
                winding += edge_winding(e, p);
            }
            if (!crosses) {
                place = select(OUTSIDE, INSIDE, winding_contains(flags.w == 1u, winding));
            }
        } else {
            let shape = load_shape(i);
            if (hard) {
                place = select(OUTSIDE, INSIDE, shape_contains(shape, p));
            } else {
                place = place_box(shape, p, reach);
            }
        }
        if (place == ACROSS) {
            across |= bit(i);
        } else if ((place == INSIDE) == subtract) {
            return 0.0;
        }
    }
    if (all(across == vec2<u32>(0u))) { return 1.0; }

    // The samples every node passes, a bit each: one node after the other, so
    // that a node is read ahead of its samples and not at each.
    var passed = vec2<u32>(0xffffffffu);
    for (var i = 0u; i < node_count; i += 1u) {
        if (!has_bit(across, i)) { continue; }
        let flags = nodes[i].flags;
        let subtract = flags.y == 1u;
        let p = node_point_idx(i, center);
        let step = sample_step(i);
        var missed = vec2<u32>(0u);
        if (HAS_PATHS && flags.x == 3u) {
            let range = nodes[i].path_range.xy;
            let even_odd = flags.w == 1u;
            for (var s = 0u; s < mapping.extent_counts.w; s += 1u) {
                if (!has_bit(passed, s)) { continue; }
                let at = vec2<f32>(vec2<u32>(s & 7u, s >> 3u)) - 3.5;
                if (path_contains(range, even_odd, p + at.x * step.xy + at.y * step.zw) == subtract) { missed |= bit(s); }
            }
        } else {
            let shape = load_shape(i);
            for (var s = 0u; s < mapping.extent_counts.w; s += 1u) {
                let at = vec2<f32>(vec2<u32>(s & 7u, s >> 3u)) - 3.5;
                if (shape_contains(shape, p + at.x * step.xy + at.y * step.zw) == subtract) { missed |= bit(s); }
            }
        }
        passed &= ~missed;
        if (all(passed == vec2<u32>(0u))) { return 0.0; }
    }
    return f32(count_bits(passed.x) + count_bits(passed.y)) / 64.0;
}
