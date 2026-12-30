// The segments of a line mesh: an instance is one segment with the points beside it, drawn as wide
// as the draw says, so another width or another transform uploads nothing.
//
// Two segments meet under a round join, and what a pixel sees there must be drawn once: a colour
// that is not opaque, and the smooth edge of one that is, would be blended twice. So a fragment
// measures how far its pixel is from its own segment and from both beside it, and is empty where
// one of those is nearer. A line cut into many short segments gives the picture it gives in one.
//
// Prepended with `include/clip.wgsl` and what it reads and `include/coverage_premultiplied.wgsl`,
// and followed by the entry points of `include/fragment_folded.wgsl` and
// `include/fragment_isolated.wgsl`.
struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct LineMesh {
    transform: vec4<f32>,
    // Where the origin of the bounds lands, and that origin.
    placed: vec4<f32>,
    // Premultiplied.
    color: vec4<f32>,
    // In device pixels, half a pixel or more.
    half_width: f32,
    clip: ClipShape,
}

@group(2) @binding(0)
var<uniform> lines: LineMesh;

// The points past this in `x` are breaks (`LineMesh::BREAK`, `LineMesh::RING_BREAK`).
const BREAKS: f32 = 1e30;

// How finely two distances are told apart, in parts of a pixel. Two draws of one distance agree
// whatever a compiler makes of the last bit.
const DISTANCE_STEPS: f32 = 1024.0;

// More steps than a pixel that is coloured is away from anything.
const NOTHING_THERE: f32 = 1e9;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    // The two ends of the segment, in device pixels from the first texel of the pass.
    @location(1) @interpolate(flat) ends: vec4<f32>,
    // The points before and after them.
    @location(2) @interpolate(flat) beside: vec4<f32>,
    // How many steps the segment before and the one after lose by: none where they win a pixel as
    // far from either, one where they do not, and `NOTHING_THERE` for a segment there is not.
    @location(3) @interpolate(flat) handicap: vec2<f32>,
}

// Whether `a` stands before `b` in an order of all points. Around a ring whose segments are all as
// far from a pixel, one of them is first.
fn isBefore(a: vec2<f32>, b: vec2<f32>) -> bool {
    return a.x < b.x || (a.x == b.x && a.y < b.y);
}

// `point` in device pixels from the first texel of the pass.
fn place(point: vec2<f32>) -> vec2<f32> {
    let linear = mat2x2<f32>(lines.transform.xy, lines.transform.zw);
    return linear * (point - lines.placed.zw) + (lines.placed.xy - viewport.root_origin);
}

@vertex
fn vs_segment(
    @builtin(vertex_index) vertex: u32,
    @location(0) before: vec2<f32>,
    @location(1) start: vec2<f32>,
    @location(2) end: vec2<f32>,
    @location(3) after: vec2<f32>,
) -> VertexOutput {
    var out: VertexOutput;
    let has_before = before.x < BREAKS;
    let has_after = after.x < BREAKS;
    let is_of_ring_alone = (!has_before && before.y > 0.0) || (!has_after && after.y > 0.0);
    if start.x >= BREAKS || end.x >= BREAKS || is_of_ring_alone {
        // One point for all four corners: a quad of no area.
        out.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return out;
    }

    let a = place(start);
    let b = place(end);
    let way = b - a;
    let long = length(way);
    let along = select(vec2<f32>(1.0, 0.0), way / max(long, 1e-6), long > 1e-6);
    // Half a pixel more than a smooth edge takes.
    let reach = lines.half_width + 1.0;
    let to_end = (vertex & 2u) != 0u;
    let to_left = (vertex & 1u) != 0u;
    let out_along = along * select(-reach, reach, to_end);
    let out_across = vec2<f32>(-along.y, along.x) * select(-reach, reach, to_left);
    let at = select(a, b, to_end) + out_along + out_across;

    let clip_x = (at.x / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - (at.y / viewport.size.y) * 2.0;
    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.world_pos = at + viewport.root_origin;
    out.ends = vec4<f32>(a, b);
    out.beside = vec4<f32>(
        select(a, place(before), has_before),
        select(b, place(after), has_after),
    );
    out.handicap = vec2<f32>(
        select(NOTHING_THERE, select(1.0, 0.0, isBefore(before, start)), has_before),
        select(NOTHING_THERE, select(0.0, 1.0, isBefore(start, end)), has_after),
    );
    return out;
}

// How far `pixel` is from the segment between `a` and `b`, which may be one point. Past an end it
// is the distance to that end alone, the same for the two segments that share it.
fn distanceTo(pixel: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let way = b - a;
    let from_a = pixel - a;
    let squared = dot(way, way);
    let share = dot(from_a, way);
    let across = abs(from_a.x * way.y - from_a.y * way.x) * inverseSqrt(max(squared, 1e-20));
    return select(
        select(across, length(pixel - b), share >= squared),
        length(from_a),
        share <= 0.0,
    );
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let clip_alpha = clipAlpha(in.clip_position.xy, in.world_pos, lines.clip);
    // The centre of the pixel and flat values alone: a place a card interpolates differs between
    // the two quads that share a join.
    let pixel = in.clip_position.xy;
    let away = distanceTo(pixel, in.ends.xy, in.ends.zw);
    let beside = vec2<f32>(
        distanceTo(pixel, in.beside.xy, in.ends.xy),
        distanceTo(pixel, in.ends.zw, in.beside.zw),
    );
    let steps = floor(away * DISTANCE_STEPS);
    let steps_beside = floor(beside * DISTANCE_STEPS) + in.handicap;
    let is_nearest = all(steps_beside > vec2<f32>(steps));
    let covered = clamp(lines.half_width + 0.5 - away, 0.0, 1.0);
    return ShadedFragment(lines.color, select(0.0, covered, is_nearest) * clip_alpha);
}
