// 2D-in-3D perspective `Mat4` card projection with `Depth32Float` Z-testing
// and McGuire-Bavoil Weighted Blended Order-Independent Transparency (`WBOIT`).

struct ProjectiveCardUniforms {
    mvp: mat4x4<f32>,
    // x = half_width, y = half_height, z = opacity, w = source_is_premul (1.0 or 0.0)
    card_params: vec4<f32>,
    // x = window headroom over SDR white (`1.0` with no presentation blit), read by `image_sample`.
    headroom: vec4<f32>,
    // xy = scale, zw = offset, from the card's uv to its texture's.
    texture_uv: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> card_u: ProjectiveCardUniforms;
@group(0) @binding(1)
var card_sampler: sampler;
@group(0) @binding(2)
var card_tex: texture_2d<f32>;
// `@group(0) @binding(3)` and `@binding(4)` are `image_gain_map` and `image_range_params`
// (`include/image_sample.wgsl`).

struct CardVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Both targets blend alike: `rgb` adds, `a` multiplies by what the source leaves
// uncovered (`WBOIT_ACCUM_FORMAT`, `WBOIT_WEIGHT_FORMAT`).
struct WboitOut {
    @location(0) accum: vec4<f32>,
    @location(1) weight: f32,
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> CardVertexOut {
    // Two CCW triangles spanning centered [-hw..hw, hh..-hh, 0]:
    // 0: (-hw, +hh), uv (0, 0)
    // 1: (-hw, -hh), uv (0, 1)
    // 2: (+hw, -hh), uv (1, 1)
    // 3: (-hw, +hh), uv (0, 0)
    // 4: (+hw, -hh), uv (1, 1)
    // 5: (+hw, +hh), uv (1, 0)
    let ux = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    let uy = array<f32, 6>(0.0, 1.0, 1.0, 0.0, 1.0, 0.0);
    let u = ux[vi];
    let v = uy[vi];
    let hw = card_u.card_params.x;
    let hh = card_u.card_params.y;
    let local_x = mix(-hw, hw, u);
    let local_y = mix(hh, -hh, v);

    var out: CardVertexOut;
    out.clip_pos = card_u.mvp * vec4<f32>(local_x, local_y, 0.0, 1.0);
    out.uv = vec2<f32>(u, v) * card_u.texture_uv.xy + card_u.texture_uv.zw;
    return out;
}

fn evalCardPremul(uv: vec2<f32>) -> vec4<f32> {
    let sampled = textureSample(card_tex, card_sampler, uv);
    let raw = image_sample(sampled, uv, card_sampler, card_u.headroom.x);
    let opacity = card_u.card_params.z;
    if (card_u.card_params.w > 0.5) {
        return raw * opacity;
    }
    let a = raw.a * opacity;
    return vec4<f32>(raw.rgb * a, a);
}

@fragment
fn fs_opaque(in: CardVertexOut) -> @location(0) vec4<f32> {
    let pm = evalCardPremul(in.uv);
    if (pm.a <= 1e-3) {
        discard;
    }
    return pm;
}

@fragment
fn fs_wboit(in: CardVertexOut) -> WboitOut {
    let pm = evalCardPremul(in.uv);
    if (pm.a <= 1e-4) {
        discard;
    }
    // McGuire & Bavoil (2013) depth-weighted OIT weight function over [0, 1] NDC depth.
    let z = clamp(in.clip_pos.z, 0.0, 1.0);
    let one_minus_z = 1.0 - z * 0.9;
    let z_factor = one_minus_z * one_minus_z * one_minus_z;
    let weight = clamp(max(pm.a, 0.01) * 40.0 * z_factor, 1e-2, 3e2);

    var out: WboitOut;
    out.accum = vec4<f32>(pm.rgb * weight, clamp(pm.a, 0.0, 1.0));
    out.weight = pm.a * weight;
    return out;
}
