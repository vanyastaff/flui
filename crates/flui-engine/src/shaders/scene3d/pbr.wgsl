// Cook-Torrance GGX metallic-roughness PBR shader with 4-tap PCF directional
// shadows, tangent-space normal mapping, hemisphere IBL, and ACES tone mapping.
// Each draw covers a batch of instances; a mesh instance's transform and
// material factors arrive as per-instance vertex attributes (ADR-0433).

const PI: f32 = 3.141592653589793;

struct Scene3dUniforms {
    view_proj: mat4x4<f32>,
    light_view_proj: mat4x4<f32>,
    // xyz = world camera position, w = output encoding (0 = SDR Unorm sRGB-encoded, 1 = hardware sRGB linear, 2 = HDR Rgba16Float extended-sRGB)
    camera_pos: vec4<f32>,
    // xyz = linear sky * intensity, w = shadow_enabled (1.0 or 0.0)
    env_sky: vec4<f32>,
    // xyz = linear ground * intensity, w = active light count (0..4)
    env_ground: vec4<f32>,
    // xyz = unit vector from surface toward light, w = uses_shadow_map (1.0 or 0.0)
    light_dirs: array<vec4<f32>, 4>,
    // xyz = linear light color * intensity
    light_colors: array<vec4<f32>, 4>,
}

@group(0) @binding(0)
var<uniform> scene_u: Scene3dUniforms;
@group(0) @binding(1)
var shadow_map: texture_depth_2d;
@group(0) @binding(2)
var shadow_sampler: sampler_comparison;

@group(1) @binding(0)
var mat_sampler: sampler;
@group(1) @binding(1)
var base_color_tex: texture_2d<f32>;
@group(1) @binding(2)
var mr_tex: texture_2d<f32>;
@group(1) @binding(3)
var normal_tex: texture_2d<f32>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
}

// One `MeshInstance` (`scene3d/uniforms.rs`), stepped per instance.
struct InstanceIn {
    @location(4) model_col0: vec4<f32>,
    @location(5) model_col1: vec4<f32>,
    @location(6) model_col2: vec4<f32>,
    @location(7) model_col3: vec4<f32>,
    @location(8) normal_col0: vec4<f32>,
    @location(9) normal_col1: vec4<f32>,
    @location(10) normal_col2: vec4<f32>,
    @location(11) base_color: vec4<f32>,
    // x = metallic, y = roughness, z = has_normal_map, w = base texture mode (0 none, 1 sRGB image, 2 premultiplied live surface)
    @location(12) pbr_params: vec4<f32>,
    // xyz = linear emissive, w = has_mr_map
    @location(13) emissive: vec4<f32>,
}

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) world_tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(flat) base_color: vec4<f32>,
    @location(5) @interpolate(flat) pbr_params: vec4<f32>,
    @location(6) @interpolate(flat) emissive: vec4<f32>,
}

fn srgbChannelToLinear(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn srgbToLinear(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgbChannelToLinear(rgb.r),
        srgbChannelToLinear(rgb.g),
        srgbChannelToLinear(rgb.b),
    );
}

fn linearChannelToSrgb(c: f32) -> f32 {
    let clamped = max(c, 0.0);
    if (clamped <= 0.0031308) {
        return clamped * 12.92;
    }
    return 1.055 * pow(clamped, 1.0 / 2.4) - 0.055;
}

fn linearToSrgb(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linearChannelToSrgb(rgb.r),
        linearChannelToSrgb(rgb.g),
        linearChannelToSrgb(rgb.b),
    );
}

fn acesFilmic(x: vec3<f32>) -> vec3<f32> {
    let v = max(x, vec3<f32>(0.0));
    return clamp((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn dGgx(nDotH: f32, alphaRoughness: f32) -> f32 {
    let a2 = alphaRoughness * alphaRoughness;
    let denom = nDotH * nDotH * (a2 - 1.0) + 1.0;
    return a2 / max(PI * denom * denom, 1e-7);
}

fn vSmithGgxCorrelated(nDotV: f32, nDotL: f32, alphaRoughness: f32) -> f32 {
    let a2 = alphaRoughness * alphaRoughness;
    let gv = nDotL * sqrt(nDotV * nDotV * (1.0 - a2) + a2);
    let gl = nDotV * sqrt(nDotL * nDotL * (1.0 - a2) + a2);
    return 0.5 / max(gv + gl, 1e-6);
}

fn fSchlick(u: f32, f0: vec3<f32>) -> vec3<f32> {
    let m = clamp(1.0 - u, 0.0, 1.0);
    let m2 = m * m;
    return f0 + (vec3<f32>(1.0) - f0) * (m2 * m2 * m);
}

fn safeNormalize(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let l2 = dot(v, v);
    return select(fallback, v * inverseSqrt(max(l2, 1e-12)), l2 > 1e-12);
}

fn sampleShadowPcf(world_pos: vec3<f32>, nDotL: f32) -> f32 {
    let light_clip = scene_u.light_view_proj * vec4<f32>(world_pos, 1.0);
    if (light_clip.w <= 0.0) {
        return 1.0;
    }
    let ndc = light_clip.xyz / light_clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z < 0.0 || ndc.z > 1.0) {
        return 1.0;
    }
    let bias = max(0.0025 * (1.0 - nDotL), 0.0008);
    let ref_z = ndc.z - bias;
    let shadow_dims = max(vec2<f32>(textureDimensions(shadow_map)), vec2<f32>(1.0));
    let texel = vec2<f32>(1.0) / shadow_dims;
    let s0 = textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-0.5, -0.5) * texel, ref_z);
    let s1 = textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(0.5, -0.5) * texel, ref_z);
    let s2 = textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-0.5, 0.5) * texel, ref_z);
    let s3 = textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(0.5, 0.5) * texel, ref_z);
    return 0.25 * (s0 + s1 + s2 + s3);
}

@vertex
fn vs_main(in: VertexIn, instance: InstanceIn) -> VertexOut {
    var out: VertexOut;
    let model = mat4x4<f32>(instance.model_col0, instance.model_col1, instance.model_col2, instance.model_col3);
    let world4 = model * vec4<f32>(in.position, 1.0);
    out.clip_pos = scene_u.view_proj * world4;
    let inv_w = select(1.0, 1.0 / world4.w, abs(world4.w) > 1e-6);
    out.world_pos = world4.xyz * inv_w;

    let nmat = mat3x3<f32>(
        instance.normal_col0.xyz,
        instance.normal_col1.xyz,
        instance.normal_col2.xyz,
    );
    out.world_normal = safeNormalize(nmat * in.normal, vec3<f32>(0.0, 0.0, 1.0));
    let wt = safeNormalize((model * vec4<f32>(in.tangent.xyz, 0.0)).xyz, vec3<f32>(1.0, 0.0, 0.0));
    out.world_tangent = vec4<f32>(wt, in.tangent.w);
    out.uv = in.uv;
    out.base_color = instance.base_color;
    out.pbr_params = instance.pbr_params;
    out.emissive = instance.emissive;
    return out;
}

// Shades a fragment and answers its premultiplied, output-encoded colour.
// The three texture samples come first, before any branch on a per-fragment
// value, so their implicit derivatives are taken in uniform control flow.
fn shadePremultiplied(in: VertexOut, is_front: bool) -> vec4<f32> {
    let raw_tex = textureSample(base_color_tex, mat_sampler, in.uv);
    let mr_sample = textureSample(mr_tex, mat_sampler, in.uv);
    let nrm_sample = textureSample(normal_tex, mat_sampler, in.uv);

    let straight_tex = select(raw_tex.rgb, raw_tex.rgb / max(raw_tex.a, 1e-5), in.pbr_params.w > 1.5);
    let tex_linear = select(straight_tex, srgbToLinear(straight_tex), in.pbr_params.w > 0.5);
    let base_linear = srgbToLinear(in.base_color.rgb) * tex_linear;
    let alpha = clamp(in.base_color.a * raw_tex.a, 0.0, 1.0);
    if (alpha <= 1e-4) {
        discard;
    }

    var metallic = in.pbr_params.x;
    var perceptual_roughness = in.pbr_params.y;
    if (in.emissive.w > 0.5) {
        perceptual_roughness = clamp(perceptual_roughness * mr_sample.g, 0.04, 1.0);
        metallic = clamp(metallic * mr_sample.b, 0.0, 1.0);
    }
    let alpha_roughness = perceptual_roughness * perceptual_roughness;

    var n = safeNormalize(in.world_normal, vec3<f32>(0.0, 0.0, 1.0));
    if (!is_front) {
        n = -n;
    }
    if (in.pbr_params.z > 0.5) {
        let ortho_fallback = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.9);
        let t = safeNormalize(in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz), ortho_fallback);
        let b = cross(n, t) * in.world_tangent.w;
        let tsn = nrm_sample.xyz * 2.0 - vec3<f32>(1.0);
        n = safeNormalize(t * tsn.x + b * tsn.y + n * tsn.z, n);
    }

    let v = safeNormalize(scene_u.camera_pos.xyz - in.world_pos, vec3<f32>(0.0, 0.0, 1.0));
    let nDotV = clamp(abs(dot(n, v)), 1e-4, 1.0);

    let f0 = mix(vec3<f32>(0.04), base_linear, metallic);
    let diffuse_color = base_linear * (1.0 - metallic);

    var radiance = in.emissive.xyz;
    let light_count = u32(scene_u.env_ground.w);

    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        if (i >= light_count) {
            break;
        }
        let l_dir = safeNormalize(scene_u.light_dirs[i].xyz, vec3<f32>(0.0, 1.0, 0.0));
        let nDotL = clamp(dot(n, l_dir), 0.0, 1.0);
        if (nDotL > 0.0) {
            let h = safeNormalize(v + l_dir, n);
            let nDotH = clamp(dot(n, h), 0.0, 1.0);
            let vDotH = clamp(dot(v, h), 0.0, 1.0);

            let d = dGgx(nDotH, alpha_roughness);
            let vis = vSmithGgxCorrelated(nDotV, nDotL, alpha_roughness);
            let f = fSchlick(vDotH, f0);

            let spec = d * vis * f;
            let kD = (vec3<f32>(1.0) - f) * (1.0 - metallic);
            let diff = kD * diffuse_color * (1.0 / PI);

            var shadow = 1.0;
            if (scene_u.env_sky.w > 0.5 && scene_u.light_dirs[i].w > 0.5) {
                shadow = sampleShadowPcf(in.world_pos, nDotL);
            }
            radiance = radiance + (diff + spec) * scene_u.light_colors[i].xyz * (nDotL * shadow);
        }
    }

    // Hemisphere diffuse + view-dependent Fresnel environment approximation.
    let hemi_mix = n.y * 0.5 + 0.5;
    let env_irradiance = mix(scene_u.env_ground.xyz, scene_u.env_sky.xyz, hemi_mix);
    let r_dir = reflect(-v, n);
    let spec_hemi = mix(scene_u.env_ground.xyz, scene_u.env_sky.xyz, r_dir.y * 0.5 + 0.5);
    let f_env = fSchlick(nDotV, f0);
    let env_spec = spec_hemi * f_env * (1.0 - perceptual_roughness * 0.75);
    let env_diff = env_irradiance * diffuse_color * (1.0 - f_env);
    radiance = max(radiance + env_diff + env_spec, vec3<f32>(0.0));

    let out_mode = scene_u.camera_pos.w;
    var encoded: vec3<f32>;
    if (out_mode > 1.5) {
        // Extended-sRGB HDR (`Rgba16Float`): preserve > 1.0 linear highlights in extended sRGB.
        encoded = linearToSrgb(radiance);
    } else if (out_mode > 0.5) {
        // Hardware `*_Srgb` target: tone-map in linear light; hardware encodes sRGB on write.
        encoded = acesFilmic(radiance);
    } else {
        // Gamma-space SDR `Unorm` target: tone-map and sRGB-encode in shader.
        encoded = linearToSrgb(acesFilmic(radiance));
    }
    return vec4<f32>(encoded * alpha, alpha);
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    return shadePremultiplied(in, is_front);
}

struct WboitOut {
    @location(0) accum: vec4<f32>,
    @location(1) reveal: f32,
}

// A translucent instance's contribution to weighted blended order-independent
// transparency (McGuire and Bavoil 2013), with the depth weight the
// projective cards use, so the result does not depend on draw order.
@fragment
fn fs_wboit(in: VertexOut, @builtin(front_facing) is_front: bool) -> WboitOut {
    let pm = shadePremultiplied(in, is_front);
    let z = clamp(in.clip_pos.z, 0.0, 1.0);
    let one_minus_z = 1.0 - z * 0.9;
    let z_factor = one_minus_z * one_minus_z * one_minus_z;
    let weight = clamp(max(pm.a, 0.01) * 40.0 * z_factor, 1e-2, 3e2);

    var out: WboitOut;
    out.accum = vec4<f32>(pm.rgb * weight, pm.a * weight);
    out.reveal = pm.a;
    return out;
}
