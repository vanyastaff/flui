// Directional light shadow-map depth pass (`Depth32Float`). Each draw covers a
// batch of instances of one mesh; the instance's model matrix arrives as
// per-instance vertex attributes (ADR-0433).

// The first 128 bytes of the scene's uniforms (`Scene3dUniforms`).
struct ShadowUniforms {
    view_proj: mat4x4<f32>,
    light_view_proj: mat4x4<f32>,
}

@group(0) @binding(0)
var<uniform> shadow_u: ShadowUniforms;

struct ShadowVertexInput {
    @location(0) position: vec3<f32>,
}

// The `model` field of a `MeshInstance`, stepped per instance.
struct ShadowInstanceInput {
    @location(4) model_col0: vec4<f32>,
    @location(5) model_col1: vec4<f32>,
    @location(6) model_col2: vec4<f32>,
    @location(7) model_col3: vec4<f32>,
}

@vertex
fn vs_main(in: ShadowVertexInput, instance: ShadowInstanceInput) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(instance.model_col0, instance.model_col1, instance.model_col2, instance.model_col3);
    let world = model * vec4<f32>(in.position, 1.0);
    return shadow_u.light_view_proj * world;
}
