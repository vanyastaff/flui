// The depths a light sees of cut-outs, which are there where the alpha of their base colour
// reaches their cutoff (ADR-0583): `shadow_depth.wgsl` with a fragment stage that reads it.

// One view of a light, `SHADOW_VIEW_SIZE` bytes at a dynamic offset.
struct ShadowView {
    view_proj: mat4x4<f32>,
}

@group(0) @binding(0)
var<uniform> shadow_view: ShadowView;

@group(1) @binding(0)
var mat_sampler: sampler;
@group(1) @binding(1)
var base_color_tex: texture_2d<f32>;

struct CutoutVertexInput {
    @location(0) position: vec3<f32>,
    @location(3) uv: vec2<f32>,
    @location(14) color: vec4<f32>,
}

// Of a `MeshInstance`, stepped per instance.
struct CutoutInstanceInput {
    @location(4) model_col0: vec4<f32>,
    @location(5) model_col1: vec4<f32>,
    @location(6) model_col2: vec4<f32>,
    @location(7) model_col3: vec4<f32>,
    @location(10) cutoff: f32,
    @location(11) base_alpha: f32,
}

struct CutoutVertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // x = the alpha every texel is multiplied by, y = the cutoff
    @location(1) @interpolate(flat) alpha: vec2<f32>,
    @location(2) vertex_alpha: f32,
}

@vertex
fn vs_main(in: CutoutVertexInput, instance: CutoutInstanceInput) -> CutoutVertexOutput {
    var out: CutoutVertexOutput;
    let model = mat4x4<f32>(instance.model_col0, instance.model_col1, instance.model_col2, instance.model_col3);
    out.clip_pos = shadow_view.view_proj * (model * vec4<f32>(in.position, 1.0));
    out.uv = in.uv;
    out.vertex_alpha = in.color.a;
    out.alpha = vec2<f32>(instance.base_alpha, instance.cutoff);
    return out;
}

// The first level: the others hold how much of leaves and gaps is there, and a plant of few texels in
// the atlas would cast nothing. The comparison of the shadow averages what the texels missed.
@fragment
fn fs_main(in: CutoutVertexOutput) {
    let alpha = textureSampleLevel(base_color_tex, mat_sampler, in.uv, 0.0).a * in.alpha.x * in.vertex_alpha;
    if (alpha < in.alpha.y) {
        discard;
    }
}
