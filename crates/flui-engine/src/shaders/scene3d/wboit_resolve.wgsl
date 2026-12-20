// Weighted Blended OIT (`WBOIT`) fullscreen resolve pass.

@group(0) @binding(0)
var accum_tex: texture_2d<f32>;
@group(0) @binding(1)
var reveal_tex: texture_2d<f32>;

struct ResolveVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> ResolveVertexOut {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    var out: ResolveVertexOut;
    out.clip_pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return out;
}

@fragment
fn fs_main(in: ResolveVertexOut) -> @location(0) vec4<f32> {
    let coord = vec2<i32>(in.clip_pos.xy);
    let revealage = clamp(textureLoad(reveal_tex, coord, 0).r, 0.0, 1.0);
    if (revealage >= 0.9999) {
        discard;
    }
    // Clamp `Rgba16Float` accumulation to finite `f16` range so saturated weights never divide `Inf / Inf = NaN`,
    // while preserving negative wide-gamut extended-sRGB channels in `accum.rgb`.
    let raw_accum = textureLoad(accum_tex, coord, 0);
    let accum = vec4<f32>(
        clamp(raw_accum.rgb, vec3<f32>(-65504.0), vec3<f32>(65504.0)),
        clamp(raw_accum.a, 0.0, 65504.0),
    );
    let avg_rgb = accum.rgb / max(accum.a, 1e-5);
    let coverage = 1.0 - revealage;
    return vec4<f32>(avg_rgb * coverage, coverage);
}
