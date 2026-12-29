// The vertices of a program over the tiles of a path (ADR-0555), whose pieces are its coverage.
// Its `uv` spans the box of the contour. `fragment_program_shape.wgsl` stands in its place for a
// box or a mask.
//
// Prepended with `include/path_coverage.wgsl`.

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    @location(1) local_pos: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) in_reach: vec2<f32>,
    @location(4) @interpolate(flat) half_box: vec2<f32>,
    // The corners of a tile differ only in the corner bits, which the fragment stage does not
    // read.
    @location(5) @interpolate(flat) pieces: vec2<u32>,
}

@vertex
fn vs_tiles(@location(0) position: vec2<f32>, @location(4) pieces: vec2<u32>) -> VertexOutput {
    let placed = flui_host.corner_radii;
    let local_pos = position * placed.x + placed.yz;
    // As the box does: no path is without an area, but a side may underflow.
    let size = max(flui_host.bounds.zw, vec2<f32>(1e-6));
    var out = buildHostVertexOutput(local_pos, local_pos / size);
    out.in_reach = pathCornerInReach(pieces);
    out.half_box = pathHalfBox(flui_host.transform * placed.x, pieces);
    out.pieces = pieces;
    return out;
}

fn programUv(in: VertexOutput) -> vec2<f32> {
    return clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0));
}

fn shapeCoverage(in: VertexOutput, centered: vec2<f32>, derivatives: ScreenDerivatives) -> f32 {
    return pathCoverage(in.in_reach, in.half_box, in.pieces);
}

fn withVertexColor(in: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    return color;
}
