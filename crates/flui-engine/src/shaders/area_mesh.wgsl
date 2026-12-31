// The triangles of an area mesh, in one colour: a pixel is filled whole or not at all, by where its
// centre lies. The lines around them smooth the edge (`line_mesh.wgsl`).
//
// Prepended with `include/clip.wgsl` and what it reads, `include/coverage_premultiplied.wgsl` and
// `include/mesh_pen.wgsl`, and followed by the entry points of `include/fragment_folded.wgsl` and
// `include/fragment_isolated.wgsl`.
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
}

@vertex
fn vs_area(@location(0) point: vec2<f32>) -> VertexOutput {
    var out: VertexOutput;
    let at = place(point);
    let clip_x = (at.x / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - (at.y / viewport.size.y) * 2.0;
    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.world_pos = at + viewport.root_origin;
    return out;
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    return ShadedFragment(pen.color, clipAlpha(in.clip_position.xy, in.world_pos, pen.clip));
}
