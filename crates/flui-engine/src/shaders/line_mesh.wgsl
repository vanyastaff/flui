// The lines of a mesh, whole (`include/line_segment.wgsl`).
//
// Prepended with `include/clip.wgsl` and what it reads, `include/coverage_premultiplied.wgsl`,
// `include/mesh_pen.wgsl` and `include/line_segment.wgsl`, and followed by the entry points of
// `include/fragment_folded.wgsl` and `include/fragment_isolated.wgsl`.
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    // Of `Segment`.
    @location(1) @interpolate(flat) ends: vec4<f32>,
    @location(2) @interpolate(flat) beside: vec4<f32>,
    @location(3) @interpolate(flat) handicap: vec2<f32>,
}

@vertex
fn vs_segment(
    @builtin(vertex_index) vertex: u32,
    @location(0) before: vec2<f32>,
    @location(1) start: vec2<f32>,
    @location(2) end: vec2<f32>,
    @location(3) after: vec2<f32>,
) -> VertexOutput {
    let segment = placeSegment(vertex, before, start, end, after);
    return VertexOutput(
        segment.clip_position,
        segment.world_pos,
        segment.ends,
        segment.beside,
        segment.handicap,
    );
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let clip_alpha = clipAlpha(in.clip_position.xy, in.world_pos, pen.clip);
    // The centre of the pixel and flat values alone: a place a card interpolates differs between
    // the two quads that share a join.
    let pixel = in.clip_position.xy;
    let away = distanceTo(pixel, in.ends.xy, in.ends.zw);
    let covered = coveredBySegment(pixel, away, in.ends, in.beside, in.handicap);
    return ShadedFragment(pen.color, covered * clip_alpha);
}
