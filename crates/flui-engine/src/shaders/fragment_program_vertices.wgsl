// A program over a vertex mesh, whose vertices hold their own `uv` and a colour the program's is
// combined with (ADR-0457 §2), where `fragment_program_shape.wgsl` has neither.
//
// Prepended with `include/vertex_blend.wgsl`.

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    @location(1) local_pos: vec2<f32>,
    @location(2) uv: vec2<f32>,
    // Premultiplied.
    @location(3) vertex_color: vec4<f32>,
}

@vertex
fn vs_textured_mesh(
    @location(0) unit: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> VertexOutput {
    var out = buildHostVertexOutput(unit * flui_host.bounds.zw, uv);
    out.vertex_color = color;
    return out;
}

// Past `0..=1` where a texture coordinate lies outside the mesh.
fn programUv(in: VertexOutput) -> vec2<f32> {
    return in.uv;
}

// `color` is straight, and so is the answer.
fn withVertexColor(in: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    let mixed = blendVertexColor(
        vec4<f32>(color.rgb * color.a, color.a),
        in.vertex_color,
        flui_host.corner_radii,
        flui_host.paint_meta.y,
    );
    if (mixed.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(mixed.rgb / mixed.a, mixed.a);
}

// Triangles are their own coverage.
fn shapeCoverage(in: VertexOutput, centered: vec2<f32>, derivatives: ScreenDerivatives) -> f32 {
    return 1.0;
}
