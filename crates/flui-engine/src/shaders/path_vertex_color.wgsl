// What a mesh of a path in one colour (`shape.wgsl`, `shape_instanced.wgsl`) hands on.

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    // Device-space position, in which the clip is measured. `clip_position` is in
    // NDC by the time the fragment stage sees it, so it cannot serve here.
    @location(1) world_pos: vec2<f32>,
}
