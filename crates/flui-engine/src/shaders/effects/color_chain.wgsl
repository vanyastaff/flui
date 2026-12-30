// Fused multi-stage color-filter chain (ColorMatrix, Mode, Gamma) executed in
// a single fullscreen pass over premultiplied RGBA using shared color_filter
// arithmetic. Avoids N-1 intermediate offscreen targets and render passes.
import package::color_filter::{ImageSourceFilter, filter_gamma, filter_matrix, filter_mode, premultiplied, straightened};

struct ColorChainUniforms {
    count: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
    stages: array<ImageSourceFilter, 8>,
}

@group(0) @binding(0)
var<uniform> u: ColorChainUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

@group(0) @binding(2)
var src_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0)       uv:       vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    var out: VertexOutput;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    var pm = textureSample(src_texture, src_sampler, in.uv);
    for (var i = 0u; i < u.count; i = i + 1u) {
        // Each member is read where it is used: a copy of the whole stage, matrix and all, out of an array
        // indexed at run time crashes the shader compiler of Adreno drivers (Galaxy S21, Android 15).
        if u.stages[i].kind == 1u {
            pm = filter_mode(premultiplied(u.stages[i].color), pm, u.stages[i].mode);
        } else if u.stages[i].kind == 0u {
            pm = filter_matrix(straightened(pm), u.stages[i].matrix, u.stages[i].offset);
        } else {
            pm = filter_gamma(straightened(pm), u.stages[i].mode);
        }
    }
    return pm;
}
