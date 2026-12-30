// The vertices of an image over the tiles of a path (ADR-0555), whose pieces are its coverage,
// where `image_shader_shape.wgsl` has a box or triangles.
//
// Prepended with `include/path_coverage.wgsl` and `include/path_lean.wgsl`.

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    // Where the fragment lies, relative to the bounds' origin.
    @location(1) local_pos: vec2<f32>,
    // The viewport's headroom, handed on so the fragment stage binds no uniform
    // buffer for it: a device may allow only two per stage.
    @location(2) @interpolate(flat) headroom: f32,
    @location(3) in_reach: vec2<f32>,
    @location(4) @interpolate(flat) half_box: vec2<f32>,
    // The corners of a tile differ only in the corner bits, which the fragment stage does not
    // read.
    @location(5) @interpolate(flat) pieces: vec2<u32>,
}

@vertex
fn vs_tiles(@location(0) position: vec2<f32>, @location(4) pieces: vec2<u32>) -> VertexOutput {
    let placed = img_u.corner_radii;
    let local_pos = pathUnleaned(position, placed.w) * placed.x + placed.yz;
    var out = buildVertexOutput(local_pos);
    out.local_pos = local_pos;
    out.in_reach = pathCornerInReach(pieces);
    out.half_box = pathHalfBox(pathLeaned(img_u.transform * placed.x, placed.w), pieces);
    out.pieces = pieces;
    return out;
}

fn sampledPoint(in: VertexOutput) -> vec2<f32> {
    return in.local_pos;
}

fn shapeCoverage(in: VertexOutput) -> f32 {
    return pathCoverage(in.in_reach, in.half_box, in.pieces);
}

fn withVertexColor(in: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    return color;
}
