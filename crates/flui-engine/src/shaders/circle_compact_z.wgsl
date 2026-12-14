// Ultra-compact 32-byte axis-aligned uniform circle shader for Painter's-Order
// Early-Z Pass 2 (2× smaller than 64-byte `CircleInstance`): skips clip SDF and full
// 2×2 affine transform while keeping bit-identical L2 gradient AA.

struct VertexInput {
    @location(0) position: vec2<f32>,
}

struct InstanceInput {
    /// `[cx, cy, device_radius, depth_z]`
    @location(2) center_radius_z: vec4<f32>,
    @location(3) color: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) unit_pos: vec2<f32>,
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
    let r = max(instance.center_radius_z.z, 1e-6);
    let exp_unit = (vertex.position * 2.0 - 1.0) * (1.0 + 1.5 / r);
    let device_pos = instance.center_radius_z.xy + exp_unit * r;

    let clip_x = ((device_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((device_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    out.position = vec4<f32>(clip_x, clip_y, instance.center_radius_z.w, 1.0);
    out.color = instance.color;
    out.unit_pos = exp_unit;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let d = length(in.unit_pos) - 1.0;
    let aa = max(length(vec2<f32>(dpdx(d), dpdy(d))) * 0.5, 1e-6);
    let alpha = 1.0 - smoothstep(-aa, aa, d);
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
