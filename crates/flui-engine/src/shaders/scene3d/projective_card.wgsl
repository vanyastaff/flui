// 2D-in-3D perspective `Mat4` card projection with `Depth32Float` Z-testing
// and McGuire-Bavoil Weighted Blended Order-Independent Transparency (`WBOIT`).

@group(0) @binding(0)
var card_sampler: sampler;
@group(0) @binding(1)
var card_tex: texture_2d<f32>;
// `@group(0) @binding(3)` and `@binding(4)` are `image_gain_map` and `image_range_params`
// (`include/image_sample.wgsl`).

// `CardInstance`, `scene3d/uniforms.rs`.
struct CardInstance {
    @location(0) mvp_col0: vec4<f32>,
    @location(1) mvp_col1: vec4<f32>,
    @location(2) mvp_col2: vec4<f32>,
    @location(3) mvp_col3: vec4<f32>,
    // x = half_width, y = half_height, z = opacity, w = source_is_premul (1.0 or 0.0)
    @location(4) params: vec4<f32>,
    // xy = scale, zw = offset, from the card's uv to its texture's.
    @location(5) texture_uv: vec4<f32>,
    // The window's headroom over SDR white (`1.0` with no presentation blit), read by `image_sample`.
    @location(6) headroom: f32,
}

struct CardVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // x = opacity, y = source_is_premul, z = headroom
    @location(1) @interpolate(flat) params: vec3<f32>,
}

// Both targets blend alike: `rgb` adds, `a` multiplies by what the source leaves
// uncovered (`WBOIT_ACCUM_FORMAT`, `WBOIT_WEIGHT_FORMAT`).
struct WboitOut {
    @location(0) accum: vec4<f32>,
    @location(1) weight: f32,
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, card: CardInstance) -> CardVertexOut {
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
    let hw = card.params.x;
    let hh = card.params.y;
    let local_x = mix(-hw, hw, u);
    let local_y = mix(hh, -hh, v);

    let mvp = mat4x4<f32>(card.mvp_col0, card.mvp_col1, card.mvp_col2, card.mvp_col3);
    var out: CardVertexOut;
    out.clip_pos = mvp * vec4<f32>(local_x, local_y, 0.0, 1.0);
    out.uv = vec2<f32>(u, v) * card.texture_uv.xy + card.texture_uv.zw;
    out.params = vec3<f32>(card.params.z, card.params.w, card.headroom);
    return out;
}

fn evalCardPremul(uv: vec2<f32>, params: vec3<f32>) -> vec4<f32> {
    let sampled = textureSample(card_tex, card_sampler, uv);
    let premul = select(vec4<f32>(sampled.rgb * sampled.a, sampled.a), sampled, params.y > 0.5);
    return image_sample(premul, uv, card_sampler, params.z) * params.x;
}

@fragment
fn fs_opaque(in: CardVertexOut) -> @location(0) vec4<f32> {
    let pm = evalCardPremul(in.uv, in.params);
    if (pm.a <= 1e-3) {
        discard;
    }
    return pm;
}

@fragment
fn fs_wboit(in: CardVertexOut) -> WboitOut {
    let pm = evalCardPremul(in.uv, in.params);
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
