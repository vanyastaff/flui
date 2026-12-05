// Directional light shadow-map depth pass (`Depth32Float`).

struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
    model: mat4x4<f32>,
}

@group(0) @binding(0)
var<uniform> shadow_u: ShadowUniforms;

struct ShadowVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
}

@vertex
fn vs_main(in: ShadowVertexInput) -> @builtin(position) vec4<f32> {
    let world = shadow_u.model * vec4<f32>(in.position, 1.0);
    return shadow_u.light_view_proj * world;
}
