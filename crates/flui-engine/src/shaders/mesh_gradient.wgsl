// A gradient over a mesh whose vertices name the place each reads it at and a colour it is
// combined with (ADR-0457 §2).
//
// Prepended with `include/clip.wgsl` and what it reads, the gradient's stops at group 1,
// `gradients/header.wgsl`, `include/vertex_blend.wgsl` and `include/coverage_premultiplied.wgsl`,
// and followed by the entry points of `include/fragment_folded.wgsl` and
// `include/fragment_isolated.wgsl`.
struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct MeshGradient {
    transform: vec4<f32>,
    // Where the origin of the mesh's bounds lands, and their size.
    placed: vec4<f32>,
    // The flags, the stop count and the first stop, as `GradientHeader::ramp`.
    ramp: vec4<u32>,
    // `[box width, box height, opacity, product]`.
    box_and_opacity: vec4<f32>,
    geometry: vec4<f32>,
    focal: vec4<f32>,
    // How the vertex colour is combined, with `product` (`blendVertexColor`).
    vertex_factors: vec4<f32>,
    clip: ClipShape,
}

@group(2) @binding(0)
var<uniform> mesh: MeshGradient;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    // In the gradient's box.
    @location(1) place: vec2<f32>,
    // Premultiplied.
    @location(2) vertex_color: vec4<f32>,
}

@vertex
fn vs_textured_mesh(
    @location(0) unit: vec2<f32>,
    @location(1) place: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> VertexOutput {
    let linear = mat2x2<f32>(mesh.transform.xy, mesh.transform.zw);
    let world_pos = linear * (unit * mesh.placed.zw) + mesh.placed.xy;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;
    return VertexOutput(vec4<f32>(clip_x, clip_y, 0.0, 1.0), world_pos, place, color);
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let clip_alpha = clipAlpha(in.clip_position.xy, in.world_pos, mesh.clip);
    let gradient = GradientHeader(
        1.0,
        mesh.box_and_opacity.xy,
        mesh.ramp.xyz,
        mesh.geometry,
        mesh.focal,
    );
    let straight = gradientColorAt(gradient, in.place, in.clip_position.xy);
    let color = blendVertexColor(
        vec4<f32>(straight.rgb * straight.a, straight.a),
        in.vertex_color,
        mesh.vertex_factors,
        mesh.box_and_opacity.w,
    );
    return ShadedFragment(color * mesh.box_and_opacity.z, clip_alpha);
}
