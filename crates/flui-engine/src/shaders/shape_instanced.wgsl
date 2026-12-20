// Instanced vertex shader for GPU-resident cached path meshes (ADR-0466 §2).
//
// Vertex slot 0 holds untransformed local positions (`[f32; 2]`, 8 bytes);
// vertex slot 1 holds 40-byte `ResidentMeshDraw` instances stepped per
// instance (`[m00, m01, m10, m11, tx, ty]` affine + straight RGBA colour).
// Fragment shading and per-batch SDF clip evaluation match `shape.wgsl`.

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct ClipUniform {
    bounds: vec4<f32>,
    radii: vec4<f32>,
    radii_y: vec4<f32>,
    kind: vec4<u32>,
    device_to_local: vec4<f32>,
    local_origin: vec4<f32>,
}

@group(1) @binding(0)
var<uniform> clip: ClipUniform;

struct VertexInput {
    @location(0) position: vec2<f32>,
}

struct InstanceInput {
    @location(1) affine_xy: vec4<f32>,
    @location(2) affine_t: vec2<f32>,
    @location(3) color: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world_pos: vec2<f32>,
}

fn vertexStage(input: VertexInput, instance: InstanceInput) -> VertexOutput {
    var output: VertexOutput;

    let world = vec2<f32>(
        instance.affine_xy.x * input.position.x
            + instance.affine_xy.z * input.position.y
            + instance.affine_t.x,
        instance.affine_xy.y * input.position.x
            + instance.affine_xy.w * input.position.y
            + instance.affine_t.y,
    );

    let clip_x = ((world.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    output.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    output.color = instance.color;
    output.world_pos = world;

    return output;
}

fn shadeFragment(input: VertexOutput) -> ShadedFragment {
    let world_derivatives = screenDerivatives(input.world_pos);
    var shaded: ShadedFragment;
    shaded.color = input.color;
    shaded.coverage = clipAlpha(
        input.clip_position.xy,
        input.world_pos,
        world_derivatives,
        clip.bounds,
        clip.radii,
        clip.radii_y,
        clip.kind.x | (clip.kind.z << 2u),
        clip.device_to_local,
        clip.local_origin,
    );
    return shaded;
}

@vertex
fn vs_main(input: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(input, instance);
}
