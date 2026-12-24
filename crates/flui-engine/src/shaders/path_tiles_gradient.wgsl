// What the tiles of a path (`path_tiles.wgsl`) are filled with: a gradient. Where its colour
// would stand, an instance has the place of the origin of tile space in the box of the
// gradient and the index of the gradient's header among the stops
// (`ResidentMeshDraw::in_gradient`).

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) place: vec2<f32>,
    @location(1) world_pos: vec2<f32>,
    @location(2) in_reach: vec2<f32>,
    @location(3) @interpolate(flat) half_box: vec2<f32>,
    // As `VertexInput.pieces`. The corners of a tile differ only in the
    // corner bits, which the fragment stage does not read.
    @location(4) @interpolate(flat) pieces: vec2<u32>,
    @location(5) @interpolate(flat) box_size: vec2<f32>,
    @location(6) @interpolate(flat) ramp: vec3<u32>,
    @location(7) @interpolate(flat) geometry: vec4<f32>,
    @location(8) @interpolate(flat) focal: vec4<f32>,
}
