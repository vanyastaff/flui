// Ultra-fast strictly-opaque axis-aligned rectangle shader for Painter's-Order
// Early-Z pass (Skia Graphite style): no 1.5px AA fringe expansion, no SDF
// evaluation, no `discard`, hardware Hi-Z / Early-Z writes enabled.

struct VertexInput {
    @location(0) position: vec2<f32>,
}

struct InstanceInput {
    @location(2) bounds: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) depth_z: f32,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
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
    let device_pos = instance.bounds.xy + vertex.position * instance.bounds.zw;
    let clip_x = ((device_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((device_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;
    out.position = vec4<f32>(clip_x, clip_y, instance.depth_z, 1.0);
    out.color = instance.color;
    return out;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return input.color;
}
