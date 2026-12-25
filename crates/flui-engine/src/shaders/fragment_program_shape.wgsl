// The vertices of a program over a box, a path or a mask, and what its colour goes through:
// nothing. `fragment_program_vertices.wgsl` stands in its place for a vertex mesh.

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    @location(1) local_pos: vec2<f32>,
    @location(2) uv: vec2<f32>,
}

@vertex
fn vs_mesh(@location(0) unit: vec2<f32>) -> VertexOutput {
    return buildHostVertexOutput(unit * flui_host.bounds.zw, clamp(unit, vec2<f32>(0.0), vec2<f32>(1.0)));
}

fn programUv(in: VertexOutput) -> vec2<f32> {
    return clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0));
}

fn withVertexColor(in: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    return color;
}
