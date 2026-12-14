// Two-plane 4:2:0 Y'CbCr sampled in place (ADR-0444). Appended to
// `texture_instanced.wgsl`: the vertex stage, the instance and the clip fold
// are that file's, `texture_view` is the luma plane, and this file adds the
// chroma plane and the conversion.

// Interleaved Cb, Cr at half the luma plane's size in each direction.
@group(1) @binding(2)
var chroma_view: texture_2d<f32>;

// The rows of the affine map from (y, cb, cr, 1) in unorm to nonlinear
// (r, g, b): `YuvColor::rgb_rows`.
struct YuvToRgb {
    red: vec4<f32>,
    green: vec4<f32>,
    blue: vec4<f32>,
}

@group(1) @binding(3)
var<uniform> yuv_to_rgb: YuvToRgb;

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Both planes are sampled at the luma plane's coordinates: a normalized
    // coordinate names the same place in each, and the sampler's filter
    // upsamples the chroma.
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let luma = textureSampleGrad(texture_view, texture_sampler, in.uv, uv_dx, uv_dy).r;
    let chroma = textureSampleGrad(chroma_view, texture_sampler, in.uv, uv_dx, uv_dy).rg;
    let sample = vec4<f32>(luma, chroma, 1.0);
    let rgb = clamp(
        vec3<f32>(
            dot(yuv_to_rgb.red, sample),
            dot(yuv_to_rgb.green, sample),
            dot(yuv_to_rgb.blue, sample),
        ),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    // Video carries no coverage: the tint's alpha is the draw's opacity.
    return fold_clip(vec4<f32>(rgb, 1.0) * in.tint, in);
}
