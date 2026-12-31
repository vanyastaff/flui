// A matrix of colours over each texel of a premultiplied texture, for a step of a filter chain that a
// quad does not apply.
import package::color_filter::{filter_matrix, straightened};

struct ColorMatrixUniforms {
    matrix: mat4x4<f32>,
    offset: vec4<f32>,
    /// From a texel written to the one of the source under it.
    shift: vec2<i32>,
}

@group(0) @binding(0)
var<uniform> u: ColorMatrixUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    var out: VertexOutput;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureLoad(src_texture, vec2<i32>(in.position.xy) + u.shift, 0);
    return filter_matrix(straightened(texel), u.matrix, u.offset);
}
