// Compact 52-byte axis-aligned antialiased (rounded or translucent) rectangle
// shader for Painter's-Order Early-Z Pass 2 (1.54× smaller than 80-byte `RectInstance`):
// skips affine transform, clip SDF evaluation, and hard-edge branching.

struct VertexInput {
    @location(0) position: vec2<f32>,
}

struct InstanceInput {
    @location(2) bounds: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) corner_radii: vec4<f32>,
    @location(5) depth_z: f32,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) rect_size: vec2<f32>,
    @location(3) corner_radii: vec4<f32>,
}

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;
    let fringe_device = 1.5;
    let size_safe = max(instance.bounds.zw, vec2<f32>(1e-6, 1e-6));
    let expand = vec2<f32>(fringe_device) / size_safe;
    let exp_pos = vertex.position * (1.0 + 2.0 * expand) - expand;
    let device_pos = exp_pos * instance.bounds.zw + instance.bounds.xy;

    let clip_x = ((device_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((device_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    out.position = vec4<f32>(clip_x, clip_y, instance.depth_z, 1.0);
    out.color = instance.color;
    out.uv = exp_pos;
    out.rect_size = instance.bounds.zw;
    out.corner_radii = instance.corner_radii;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let p = (in.uv - 0.5) * in.rect_size;
    let dist = sdRoundedBox(p, in.rect_size * 0.5, in.corner_radii);
    let normal = sdRoundedBoxNormal(p, in.rect_size * 0.5, in.corner_radii);
    let alpha = sdfToAlpha(dist, p, normal);
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
