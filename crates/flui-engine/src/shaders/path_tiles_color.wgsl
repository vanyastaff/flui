// What the tiles of a path (`path_tiles.wgsl`) are filled with: one colour.

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world_pos: vec2<f32>,
    @location(2) in_reach: vec2<f32>,
    @location(3) @interpolate(flat) half_box: vec2<f32>,
    // As `VertexInput.pieces`. The corners of a tile differ only in the
    // corner bits, which the fragment stage does not read.
    @location(4) @interpolate(flat) pieces: vec2<u32>,
}
