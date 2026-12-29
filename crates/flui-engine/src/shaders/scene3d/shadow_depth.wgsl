// The depths a light sees, into its tile of the shadow atlas (`Depth32Float`,
// ADR-0571). Each draw covers a batch of instances of one mesh; the instance's
// model matrix arrives as per-instance vertex attributes (ADR-0434).

// One view of a light, `SHADOW_VIEW_SIZE` bytes at a dynamic offset.
struct ShadowView {
    view_proj: mat4x4<f32>,
}

@group(0) @binding(0)
var<uniform> shadow_view: ShadowView;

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
    return shadow_view.view_proj * world;
}
