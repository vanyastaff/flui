// What a mesh of a path (`shape_instanced.wgsl`) is filled with: a gradient. Where its colour
// would stand, an instance has what `path_tiles_gradient.wgsl` reads there: the mesh is cut
// from the same outline, in the same space.

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) place: vec2<f32>,
    @location(1) world_pos: vec2<f32>,
    @location(2) @interpolate(flat) box_size: vec2<f32>,
    @location(3) @interpolate(flat) ramp: vec3<u32>,
    @location(4) @interpolate(flat) geometry: vec4<f32>,
    @location(5) @interpolate(flat) focal: vec4<f32>,
}
