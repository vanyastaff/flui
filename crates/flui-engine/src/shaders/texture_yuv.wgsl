// Two-plane 4:2:0 Y'CbCr sampled in place (ADR-0444) and converted into the
// extended-range sRGB working space with its primaries and transfer function
// (ADR-0470, ADR-0477). Appended to `texture_instanced.wgsl`: the vertex stage,
// the instance and the clip fold are that file's, `texture_view` is the luma
// plane, and this file adds the chroma plane and the conversion.

// Interleaved Cb, Cr at half the luma plane's size in each direction.
@group(1) @binding(2)
var chroma_view: texture_2d<f32>;

// The affine map from (y, cb, cr, 1) in unorm to nonlinear source (r, g, b),
// the 3x3 linear matrix from the source primaries into BT.709 / sRGB primaries,
// and `[lum_r, lum_g, lum_b, mode]` (`0` SDR BT.709, `1` SDR with primaries
// matrix, `2` SMPTE ST 2084 PQ, `3` ARIB STD-B67 HLG).
struct YuvToRgb {
    red: vec4<f32>,
    green: vec4<f32>,
    blue: vec4<f32>,
    primaries_r: vec4<f32>,
    primaries_g: vec4<f32>,
    primaries_b: vec4<f32>,
    transfer: vec4<f32>,
}

@group(1) @binding(3)
var<uniform> yuv_to_rgb: YuvToRgb;

fn yuv_srgb_decode(v: vec3<f32>) -> vec3<f32> {
    let a = abs(v);
    let low = a / 12.92;
    let high = pow((a + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return sign(v) * select(high, low, a <= vec3<f32>(0.04045));
}

fn yuv_srgb_encode(v: vec3<f32>) -> vec3<f32> {
    let a = abs(v);
    let low = a * 12.92;
    let high = 1.055 * pow(max(a, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return sign(v) * select(high, low, a <= vec3<f32>(0.0031308));
}

// SMPTE ST 2084 PQ EOTF over the 203-nit HDR reference white (ITU-R BT.2408).
fn yuv_pq_linear(encoded: vec3<f32>) -> vec3<f32> {
    let m1 = 0.1593017578125;
    let m2 = 78.84375;
    let c1 = 0.8359375;
    let c2 = 18.8515625;
    let c3 = 18.6875;
    let safe_e = max(encoded, vec3<f32>(1e-12));
    let p = select(pow(safe_e, vec3<f32>(1.0 / m2)), vec3<f32>(0.0), encoded <= vec3<f32>(0.0));
    let num = max(p - vec3<f32>(c1), vec3<f32>(0.0));
    let base = num / max(vec3<f32>(c2) - c3 * p, vec3<f32>(1e-12));
    let normalized = select(
        pow(max(base, vec3<f32>(1e-12)), vec3<f32>(1.0 / m1)),
        vec3<f32>(0.0),
        num <= vec3<f32>(0.0),
    );
    return normalized * (10000.0 / 203.0);
}

// ARIB STD-B67 HLG inverse OETF and ITU-R BT.2100 Table 5 OOTF (1000-nit peak,
// system gamma 1.2) over the 203-nit HDR reference white (ADR-0477 §1).
fn yuv_hlg_linear(encoded: vec3<f32>, lum_weights: vec3<f32>) -> vec3<f32> {
    let a = 0.17883277;
    let b = 0.28466892;
    let c = 0.5599107;
    let low = encoded * encoded / 3.0;
    let high = (exp((encoded - vec3<f32>(c)) / a) + vec3<f32>(b)) / 12.0;
    let scene = select(high, low, encoded <= vec3<f32>(0.5));
    let ys = dot(lum_weights, scene);
    let gain = select(
        (1000.0 / 203.0) * pow(max(ys, 1e-12), 0.2),
        0.0,
        ys <= 0.0,
    );
    return scene * gain;
}

// The places of the chroma plane read for a pixel of a source whose luma is read in `near`, the
// first and the last of its texel centres: half a chroma texel inside the source, where the filter
// takes nothing of the chroma beside it, and the middle of a source narrower than that.
fn chromaWithin(near: vec4<f32>) -> vec4<f32> {
    let luma_texel = 1.0 / vec2<f32>(textureDimensions(texture_view));
    let chroma_texel = 1.0 / vec2<f32>(textureDimensions(chroma_view));
    let inset = 0.5 * (chroma_texel - luma_texel);
    let middle = 0.5 * (near.xy + near.zw);
    return vec4<f32>(min(near.xy + inset, middle), max(near.zw - inset, middle));
}

fn sample_yuv(in: VertexOutput) -> vec4<f32> {
    // Both planes are sampled at the luma plane's coordinates: a normalized
    // coordinate names the same place in each, and the sampler's filter
    // upsamples the chroma. Each is read inside the source alone, which a pixel of a smooth side may
    // lie past.
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let at = clamp(in.uv, in.near.xy, in.near.zw);
    let luma = textureSampleGrad(texture_view, texture_sampler, at, uv_dx, uv_dy).r;
    let within = chromaWithin(in.near);
    let chroma_at = clamp(in.uv, within.xy, within.zw);
    let chroma = textureSampleGrad(chroma_view, texture_sampler, chroma_at, uv_dx, uv_dy).rg;
    let sample = vec4<f32>(luma, chroma, 1.0);
    let nonlinear = clamp(
        vec3<f32>(
            dot(yuv_to_rgb.red, sample),
            dot(yuv_to_rgb.green, sample),
            dot(yuv_to_rgb.blue, sample),
        ),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    let mode = u32(yuv_to_rgb.transfer.w);
    var rgb = nonlinear;
    if (mode != 0u) {
        var source_linear: vec3<f32>;
        if (mode == 1u) {
            source_linear = yuv_srgb_decode(nonlinear);
        } else if (mode == 2u) {
            source_linear = yuv_pq_linear(nonlinear);
        } else {
            source_linear = yuv_hlg_linear(nonlinear, yuv_to_rgb.transfer.xyz);
        }
        var linear = vec3<f32>(
            dot(yuv_to_rgb.primaries_r.xyz, source_linear),
            dot(yuv_to_rgb.primaries_g.xyz, source_linear),
            dot(yuv_to_rgb.primaries_b.xyz, source_linear),
        );
        let peak = max(linear.r, max(linear.g, linear.b));
        let scale = select(1.0, 1.0 / max(peak, 1.0), mode >= 2u && in.headroom <= 1.0 && peak > 1.0);
        linear = linear * scale;
        rgb = yuv_srgb_encode(linear);
    }
    // Video carries no coverage: the tint's alpha is the draw's opacity.
    return vec4<f32>(rgb, 1.0) * in.tint;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return fold_coverage(sample_yuv(in), in);
}
