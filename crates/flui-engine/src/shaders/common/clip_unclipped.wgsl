// Unclipped fast-path prelude: identical SDF helpers as `common/clip.wgsl`,
// but `clipAlpha` and `finalClipCoverage` are compile-time constants (1.0) so
// unclipped runs pay zero clip ALU, zero `sdRoundedSuperellipse`, and zero
// `dpdx`/`dpdy` clip derivatives per fragment.

const CLIP_KIND_MASK: u32 = 3u;
const CLIP_HARD_BIT: u32 = 4u;

fn finalClipCoverage(attachment_pos: vec2<f32>) -> f32 {
    return 1.0;
}

fn sdRoundedBox(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    let r3 = select(r2.x, r2.y, p.y > 0.0);
    let q = abs(p) - b + vec2<f32>(r3);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r3;
}

fn sdRoundedSuperellipse(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    let r3 = select(r2.x, r2.y, p.y > 0.0);
    let q = abs(p) - b + vec2<f32>(r3);
    var distance = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0)));
    if (q.x < 0.0 && q.y < 0.0) {
        distance = max(q.x, q.y) - r3;
    } else if (r3 > 0.0) {
        let ax = max(q.x, 0.0) / r3;
        let ay = max(q.y, 0.0) / r3;
        let n_norm = sqrt(sqrt(ax * ax * ax * ax + ay * ay * ay * ay));
        distance = (n_norm - 1.0) * r3;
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

fn sdfToAlpha(dist: f32, p: vec2<f32>, normal: vec2<f32>) -> f32 {
    let slope = vec2<f32>(dot(normal, dpdx(p)), dot(normal, dpdy(p)));
    let edge_width = max(length(slope) * 0.5, 1e-6);
    return 1.0 - smoothstep(-edge_width, edge_width, dist);
}

fn clipAlpha(
    attachment_pos: vec2<f32>,
    world_pos: vec2<f32>,
    clip_bounds: vec4<f32>,
    clip_radii: vec4<f32>,
    clip_kind_packed: u32,
    device_to_local: vec4<f32>,
    local_origin: vec4<f32>,
) -> f32 {
    return 1.0;
}

fn clipAlphaFromTable(attachment_pos: vec2<f32>, world_pos: vec2<f32>, clip_id: u32) -> f32 {
    return 1.0;
}
