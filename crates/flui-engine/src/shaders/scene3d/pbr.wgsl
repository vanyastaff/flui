// Cook-Torrance GGX metallic-roughness PBR shader with 4-tap PCF
// shadows (ADR-0573), point and spot lights, tangent-space normal mapping,
// spherical-harmonic image-based light through the split-sum DFG table, and
// ACES tone mapping (ADR-0435). Each draw covers a batch of instances; a mesh
// instance's transform and material factors arrive as per-instance vertex
// attributes (ADR-0434).

const PI: f32 = 3.141592653589793;
const MAX_PUNCTUAL_LIGHTS: u32 = 8u;
const MAX_DIRECTIONAL_LIGHTS: u32 = 4u;
// Texels a surface the light only grazes is lifted by beyond the one every surface is.
const SHADOW_GRAZING_LIFT: f32 = 2.0;

// One point or spot light (`GpuPunctualLight`, `scene3d/uniforms.rs`).
struct PunctualLight {
    // xyz = world position, w = 1 / range^2 (0 = no range)
    position: vec4<f32>,
    // xyz = linear colour * intensity
    color: vec4<f32>,
    // xyz = unit axis from the light toward the scene
    direction: vec4<f32>,
    // x = scale, y = offset of the cone's ramp in cos(angle)
    cone: vec4<f32>,
}

// Where the shadow of a light is in `shadow_atlas` (`GpuLightShadow`, `scene3d/uniforms.rs`).
struct LightShadow {
    // The columns of the light's view-projection, or two tile origins each for a cube.
    view: array<vec4<f32>, 4>,
    // xy = where the tile starts, zw = its extent, as shares of the atlas
    tile: vec4<f32>,
    // x = kind (0 none, 1 one view, 2 the six faces of a cube), y = side of a texel at a distance
    // of one (0 for a directional light), z, w = depth of a face at a distance d along it: z - w / d
    params: vec4<f32>,
}

struct Scene3dUniforms {
    view_proj: mat4x4<f32>,
    // xyz = world camera position, w = output encoding (0 = SDR Unorm sRGB-encoded, 1 = hardware sRGB linear, 2 = HDR Rgba16Float extended-sRGB)
    camera_pos: vec4<f32>,
    // x = directional lights drawn (0..4), y = punctual lights drawn (0..8),
    // z = last level of `environment_map` (0 = the scene has none)
    counts: vec4<u32>,
    // The environment's radiance as nine SH coefficients times its intensity (`RadianceSh9`'s order).
    radiance_sh: array<vec4<f32>, 9>,
    // xyz = unit vector from surface toward light
    light_dirs: array<vec4<f32>, 4>,
    // xyz = linear light color * intensity
    light_colors: array<vec4<f32>, 4>,
    punctual: array<PunctualLight, MAX_PUNCTUAL_LIGHTS>,
    // Of the directional lights, then of the punctual ones.
    shadows: array<LightShadow, 12>,
    // x = window headroom over SDR white (`1.0` with no presentation blit), read by `image_sample`.
    // y = the intensity of `environment_map`.
    headroom: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> scene_u: Scene3dUniforms;
@group(0) @binding(1)
var shadow_atlas: texture_depth_2d;
@group(0) @binding(2)
var shadow_sampler: sampler_comparison;
// The split-sum DFG table: (A, B) at (n.v, perceptual roughness), `scene3d/dfg.rs`.
@group(0) @binding(3)
var dfg_table: texture_2d<f32>;
@group(0) @binding(4)
var clamped_sampler: sampler;
// The scene's surroundings, level `i` blurred by the lobe of roughness `i / counts.z` (ADR-0569).
@group(0) @binding(5)
var environment_map: texture_cube<f32>;

@group(1) @binding(0)
// Of the base colour.
var mat_sampler: sampler;
@group(1) @binding(1)
var base_color_tex: texture_2d<f32>;
@group(1) @binding(2)
var mr_tex: texture_2d<f32>;
// `@group(1) @binding(3)` and `@binding(4)` are `image_gain_map` and `image_range_params`
// of `base_color_tex` (`include/image_sample.wgsl`).
@group(1) @binding(5)
var normal_tex: texture_2d<f32>;
// sRGB-encoded, a factor of the emissive radiance.
@group(1) @binding(6)
var emissive_tex: texture_2d<f32>;
// r = how much of its surroundings the point sees.
@group(1) @binding(7)
var occlusion_tex: texture_2d<f32>;
// Each map's own sampler, as it may be read at the second coordinates in another way.
@group(1) @binding(8)
var mr_sampler: sampler;
@group(1) @binding(9)
var normal_sampler: sampler;
@group(1) @binding(10)
var emissive_sampler: sampler;
@group(1) @binding(11)
var occlusion_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    // Its place on an octahedron laid flat (`offOctahedron`).
    @location(1) normal: vec2<f32>,
    @location(2) tangent: vec4<f32>,
    // xy = the first coordinates, zw = the second
    @location(3) uvs: vec4<f32>,
    // Linear shares of the base colour.
    @location(14) color: vec4<f32>,
}

// One `MeshInstance` (`scene3d/uniforms.rs`), stepped per instance.
struct InstanceIn {
    @location(4) model_col0: vec4<f32>,
    @location(5) model_col1: vec4<f32>,
    @location(6) model_col2: vec4<f32>,
    @location(7) model_col3: vec4<f32>,
    // w = how much of `occlusion_tex` is applied
    @location(8) normal_col0: vec4<f32>,
    // w = how alpha is read: 0 as it is, 1 against the cutoff, 2 so at the first level and as a share
    // of the texels that are there after it, 3 not at all
    @location(9) normal_col1: vec4<f32>,
    // w = the cutoff
    @location(10) normal_col2: vec4<f32>,
    @location(11) base_color: vec4<f32>,
    // x = metallic, y = roughness, z = normal map scale (0 = no map), w = base texture mode (0 none, 1 sRGB image, 2 premultiplied live surface)
    @location(12) pbr_params: vec4<f32>,
    // xyz = linear emissive, w = how the maps are read (`map_reading`)
    @location(13) emissive: vec4<f32>,
}

struct VertexOut {
    // The light of a cut-out is drawn where its depth is the one its coverage was drawn with.
    @builtin(position) @invariant clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) world_tangent: vec4<f32>,
    // Of the base colour.
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(flat) base_color: vec4<f32>,
    @location(5) @interpolate(flat) pbr_params: vec4<f32>,
    @location(6) @interpolate(flat) emissive: vec4<f32>,
    // x = how much of `occlusion_tex` is applied, y = how alpha is read, z = the cutoff
    @location(7) @interpolate(flat) factors: vec3<f32>,
    // Linear shares of the base colour.
    @location(8) color: vec4<f32>,
    @location(9) second_uv: vec2<f32>,
    // The texels of the base colour along each side. Asked for in the fragment stage, the compiler of
    // an Adreno (Galaxy S21) answers a shader as long as `fs_cutout` with next to nothing.
    @location(10) @interpolate(flat) base_size: vec2<f32>,
}

fn srgbToLinear(rgb: vec3<f32>) -> vec3<f32> {
    return image_srgb_decode(rgb);
}

fn linearToSrgb(rgb: vec3<f32>) -> vec3<f32> {
    return image_srgb_encode(max(rgb, vec3<f32>(0.0)));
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

// How much of the reflection reaches a point that sees `open` of its surroundings, by Lagarde's fit
// ("Physically Based Rendering in Filament", specular occlusion): a rough surface loses as much of it
// as of its diffuse light, a smooth one less head-on and more at a grazing view.
fn openToReflection(nDotV: f32, open: f32, alpha_roughness: f32) -> f32 {
    return clamp(pow(nDotV + open, exp2(-16.0 * alpha_roughness - 1.0)) - 1.0 + open, 0.0, 1.0);
}

fn safeNormalize(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let l2 = dot(v, v);
    return select(fallback, v * inverseSqrt(max(l2, 1e-12)), l2 > 1e-12);
}

// The radiance SH evaluated at a unit direction with bands 1 and 2 scaled by
// `band1` and `band2`: (1, 1) reads the radiance itself, (2/3, 1/4) its
// clamped-cosine convolution over PI, the irradiance a Lambertian surface
// reflects (Ramamoorthi and Hanrahan 2001).
fn evalRadianceSh(d: vec3<f32>, band1: f32, band2: f32) -> vec3<f32> {
    let sh = scene_u.radiance_sh;
    let l0 = sh[0].xyz * 0.282095;
    let l1 = sh[1].xyz * (0.488603 * d.y) + sh[2].xyz * (0.488603 * d.z) + sh[3].xyz * (0.488603 * d.x);
    let l2 = sh[4].xyz * (1.092548 * d.x * d.y)
        + sh[5].xyz * (1.092548 * d.y * d.z)
        + sh[6].xyz * (0.315392 * (3.0 * d.z * d.z - 1.0))
        + sh[7].xyz * (1.092548 * d.x * d.z)
        + sh[8].xyz * (0.546274 * (d.x * d.x - d.y * d.y));
    return max(l0 + l1 * band1 + l2 * band2, vec3<f32>(0.0));
}

// The reflected radiance per unit irradiance of a light from `l_dir`: the
// GGX specular lobe plus the Lambertian diffuse its Fresnel leaves.
fn directBrdf(
    n: vec3<f32>,
    v: vec3<f32>,
    l_dir: vec3<f32>,
    nDotV: f32,
    alpha_roughness: f32,
    f0: vec3<f32>,
    diffuse_color: vec3<f32>,
) -> vec3<f32> {
    let h = safeNormalize(v + l_dir, n);
    let nDotL = clamp(dot(n, l_dir), 0.0, 1.0);
    let nDotH = clamp(dot(n, h), 0.0, 1.0);
    let vDotH = clamp(dot(v, h), 0.0, 1.0);
    let d = dGgx(nDotH, alpha_roughness);
    let vis = vSmithGgxCorrelated(nDotV, nDotL, alpha_roughness);
    let f = fSchlick(vDotH, f0);
    let kD = vec3<f32>(1.0) - f;
    return d * vis * f + kD * diffuse_color * (1.0 / PI);
}

// How much of the light of slot `index` reaches the surface at `world_pos`, from 0 to 1. `normal` is
// that of the surface before its normal map, and `nDotL` the cosine to the light, `distance` away.
fn sampleShadow(index: u32, world_pos: vec3<f32>, normal: vec3<f32>, nDotL: f32, distance: f32) -> f32 {
    let kind = scene_u.shadows[index].params.x;
    if (kind < 0.5) {
        return 1.0;
    }
    let tile = scene_u.shadows[index].tile;
    let params = scene_u.shadows[index].params;
    // A texel of a light at a point covers more of the world the farther it is, so the surface is
    // read a texel's width off itself, more where the light grazes it.
    let lift = normal * (params.y * distance * (1.0 + SHADOW_GRAZING_LIFT * (1.0 - nDotL)));
    let position = world_pos + lift;
    var origin = tile.xy;
    var local: vec2<f32>;
    var depth: f32;
    if (kind > 1.5) {
        let offset = position - scene_u.punctual[index - MAX_DIRECTIONAL_LIGHTS].position.xyz;
        let face = shadowFace(offset);
        let origins = scene_u.shadows[index].view[face.index / 2u];
        origin = select(origins.xy, origins.zw, (face.index & 1u) == 1u);
        let atlas_width = f32(textureDimensions(shadow_atlas).x);
        // The tile's side at a distance of one.
        let spread = params.y * tile.z * atlas_width;
        let along = max(face.along, 1e-6);
        local = vec2<f32>(0.5) + vec2<f32>(face.across.x, -face.across.y) / (along * spread);
        depth = params.z - params.w / along;
    } else {
        let view = scene_u.shadows[index].view;
        let clip = mat4x4<f32>(view[0], view[1], view[2], view[3]) * vec4<f32>(position, 1.0);
        if (clip.w <= 0.0) {
            return 1.0;
        }
        let ndc = clip.xyz / clip.w;
        local = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        depth = ndc.z;
        if (params.y == 0.0) {
            depth = depth - max(0.0025 * (1.0 - nDotL), 0.0008);
        }
    }
    if (any(local < vec2<f32>(0.0)) || any(local > vec2<f32>(1.0)) || depth < 0.0 || depth > 1.0) {
        return 1.0;
    }
    let texel = vec2<f32>(1.0) / vec2<f32>(textureDimensions(shadow_atlas));
    // The filter stays inside the tile: past its edge is another light's.
    let low = origin + 0.5 * texel;
    let high = origin + tile.zw - 0.5 * texel;
    let uv = origin + local * tile.zw;
    var lit = 0.0;
    for (var tap = 0u; tap < 4u; tap = tap + 1u) {
        let corner = vec2<f32>(f32(tap & 1u), f32(tap >> 1u)) - vec2<f32>(0.5);
        let at = clamp(uv + corner * texel, low, high);
        lit = lit + textureSampleCompareLevel(shadow_atlas, shadow_sampler, at, depth);
    }
    return 0.25 * lit;
}

struct ShadowFace {
    index: u32,
    // The distance along the axis the face looks along.
    along: f32,
    // To the right and up in the face, at that distance.
    across: vec2<f32>,
}

// The face of the cube around a light that `offset` from it falls in (`CUBE`, `scene3d/shadows.rs`).
fn shadowFace(offset: vec3<f32>) -> ShadowFace {
    let size = abs(offset);
    if (size.x >= size.y && size.x >= size.z) {
        let ahead = offset.x > 0.0;
        return ShadowFace(select(1u, 0u, ahead), size.x, vec2<f32>(select(-offset.z, offset.z, ahead), offset.y));
    }
    if (size.y >= size.z) {
        let ahead = offset.y > 0.0;
        return ShadowFace(select(3u, 2u, ahead), size.y, vec2<f32>(select(-offset.x, offset.x, ahead), offset.z));
    }
    let ahead = offset.z > 0.0;
    return ShadowFace(select(5u, 4u, ahead), size.z, vec2<f32>(select(offset.x, -offset.x, ahead), offset.y));
}

// The direction at `place` of an octahedron whose lower half is folded out over the corners of a square.
fn offOctahedron(place: vec2<f32>) -> vec3<f32> {
    let height = 1.0 - abs(place.x) - abs(place.y);
    let back = max(-height, 0.0);
    return normalize(vec3<f32>(place - select(vec2<f32>(-back), vec2<f32>(back), place >= vec2<f32>(0.0)), height));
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
    let normal = offOctahedron(in.normal);
    out.world_normal = safeNormalize(nmat * normal, vec3<f32>(0.0, 0.0, 1.0));
    let wt = safeNormalize((model * vec4<f32>(in.tangent.xyz, 0.0)).xyz, vec3<f32>(1.0, 0.0, 0.0));
    // The map of the normals keeps the outside outside, so under a mirror the two axes of the surface and
    // its normal turn the other way around.
    let bitangent = (model * vec4<f32>(cross(normal, in.tangent.xyz), 0.0)).xyz;
    let is_mirrored = dot(cross(out.world_normal, wt), bitangent) < 0.0;
    out.world_tangent = vec4<f32>(wt, select(in.tangent.w, -in.tangent.w, is_mirrored));
    out.uv = in.uvs.xy;
    out.second_uv = in.uvs.zw;
    out.base_size = vec2<f32>(textureDimensions(base_color_tex));
    out.base_color = instance.base_color;
    out.color = in.color;
    out.pbr_params = instance.pbr_params;
    out.emissive = instance.emissive;
    out.factors = vec3<f32>(instance.normal_col0.w, instance.normal_col1.w, instance.normal_col2.w);
    return out;
}

// `texel` of the base colour with its colour multiplied by its alpha, which is one where the material
// ignores it.
//
// `pbr_params.w` encodes base texture format:
//   0.0 = no base texture (white 1.0 linear)
//   1.0 = straight sRGB image texture (interpolated with its hidden colours; decode sRGB)
//   2.0 = premultiplied sRGB image or live 2D surface (unpremultiply + decode sRGB)
fn premultipliedBase(in: VertexOut, texel: vec4<f32>) -> vec4<f32> {
    let raw = vec4<f32>(texel.rgb, select(texel.a, 1.0, in.factors.y > 2.5));
    return select(vec4<f32>(raw.rgb * raw.a, raw.a), raw, in.pbr_params.w > 1.5);
}

// The base colour as the sampler of the materials reads it.
fn sampledBase(in: VertexOut) -> vec4<f32> {
    return premultipliedBase(in, textureSample(base_color_tex, mat_sampler, in.uv));
}

// The colour as the target stores it: `linear` where it holds light past white, and else `shown`, the
// same colour as a screen of standard range shows it.
fn encodedForTarget(linear: vec3<f32>, shown: vec3<f32>) -> vec3<f32> {
    let out_mode = scene_u.camera_pos.w;
    if (out_mode > 1.5) {
        // Extended-sRGB HDR (`Rgba16Float`): preserve > 1.0 highlights and negative wide-gamut channels.
        return image_srgb_encode(linear);
    }
    if (out_mode > 0.5) {
        // Hardware `*_Srgb` target: the hardware encodes sRGB on write.
        return shown;
    }
    // Gamma-space SDR `Unorm` target.
    return linearToSrgb(shown);
}

// The coordinates the map of `bit` is read at. A select is no branch, so the steps of a texture stay uniform.
fn uvOf(in: VertexOut, bit: u32) -> vec2<f32> {
    return select(in.uv, in.second_uv, (u32(in.emissive.w) & bit) != 0u);
}

// Shades a fragment whose base colour is `premul_base`, and answers its premultiplied,
// output-encoded colour.
// The texture samples come first, before any branch on a per-fragment
// value, so their implicit derivatives are taken in uniform control flow.
fn shadePremultiplied(in: VertexOut, is_front: bool, premul_base: vec4<f32>) -> vec4<f32> {
    let mr_sample = textureSample(mr_tex, mr_sampler, uvOf(in, 4u));
    let nrm_sample = textureSample(normal_tex, normal_sampler, uvOf(in, 8u));
    let glow_sample = textureSample(emissive_tex, emissive_sampler, uvOf(in, 16u));
    let open_sample = textureSample(occlusion_tex, occlusion_sampler, uvOf(in, 32u));

    let raw_tex = image_sample(premul_base, in.uv, mat_sampler, scene_u.headroom.x);
    let straight_tex = raw_tex.rgb / max(raw_tex.a, 1e-5);
    let needs_srgb_decode = in.pbr_params.w > 0.5;
    let tex_linear = select(straight_tex, srgbToLinear(straight_tex), needs_srgb_decode);
    // A pixel the triangle covers beside its middle mixes the colours past those of the vertices.
    let vertex_color = clamp(in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let base_linear = srgbToLinear(in.base_color.rgb) * vertex_color * tex_linear;
    // A cut-out covers a sample or does not, and its shape is drawn by who calls.
    let alpha = select(clamp(in.base_color.a * in.color.a * raw_tex.a, 0.0, 1.0), 1.0, in.factors.y > 0.5);
    if (alpha <= 1e-4) {
        discard;
    }
    let finish = u32(in.emissive.w) & 3u;
    if (finish == 2u) {
        // No light reaches it, and the tone map, which fits light to a screen, is not for its colour.
        return vec4<f32>(encodedForTarget(base_linear, base_linear) * alpha, alpha);
    }

    var metallic = in.pbr_params.x;
    var perceptual_roughness = in.pbr_params.y;
    if (finish == 1u) {
        perceptual_roughness = clamp(perceptual_roughness * mr_sample.g, 0.04, 1.0);
        metallic = clamp(metallic * mr_sample.b, 0.0, 1.0);
    }
    let alpha_roughness = perceptual_roughness * perceptual_roughness;

    var n = safeNormalize(in.world_normal, vec3<f32>(0.0, 0.0, 1.0));
    if (!is_front) {
        n = -n;
    }
    let surface_n = n;
    if (in.pbr_params.z != 0.0) {
        let ortho_fallback = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.9);
        let t = safeNormalize(in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz), ortho_fallback);
        let b = cross(n, t) * in.world_tangent.w;
        let tsn = nrm_sample.xyz * 2.0 - vec3<f32>(1.0);
        let tilt = tsn.xy * in.pbr_params.z;
        n = safeNormalize(t * tilt.x + b * tilt.y + n * tsn.z, n);
    }

    let v = safeNormalize(scene_u.camera_pos.xyz - in.world_pos, vec3<f32>(0.0, 0.0, 1.0));
    let nDotV = clamp(abs(dot(n, v)), 1e-4, 1.0);

    let f0 = mix(vec3<f32>(0.04), base_linear, metallic);
    let diffuse_color = base_linear * (1.0 - metallic);

    var radiance = in.emissive.xyz * srgbToLinear(glow_sample.rgb);
    // The DFG table is read at an explicit level, so the read needs no
    // derivative and may follow the branches above.
    let dfg = textureSampleLevel(dfg_table, clamped_sampler, vec2<f32>(nDotV, perceptual_roughness), 0.0).rg;

    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        if (i >= scene_u.counts.x) {
            break;
        }
        let l_dir = safeNormalize(scene_u.light_dirs[i].xyz, vec3<f32>(0.0, 1.0, 0.0));
        let nDotL = clamp(dot(n, l_dir), 0.0, 1.0);
        if (nDotL > 0.0) {
            let shadow = sampleShadow(i, in.world_pos, surface_n, nDotL, 1.0);
            let brdf = directBrdf(n, v, l_dir, nDotV, alpha_roughness, f0, diffuse_color);
            radiance = radiance + brdf * scene_u.light_colors[i].xyz * (nDotL * shadow);
        }
    }

    // Point and spot lights: inverse-square falloff windowed to zero at the
    // range, and the square of the cone's ramp in cos(angle) (ADR-0435 §2).
    for (var i: u32 = 0u; i < MAX_PUNCTUAL_LIGHTS; i = i + 1u) {
        if (i >= scene_u.counts.y) {
            break;
        }
        // A reference: Adreno's compiler fails on some copies of a whole struct out of an indexed array.
        let light = &scene_u.punctual[i];
        let to_light = light.position.xyz - in.world_pos;
        let distance_sq = max(dot(to_light, to_light), 1e-8);
        let l_dir = to_light * inverseSqrt(distance_sq);
        let nDotL = clamp(dot(n, l_dir), 0.0, 1.0);
        let reach = distance_sq * light.position.w;
        let window = clamp(1.0 - reach * reach, 0.0, 1.0);
        let falloff = window * window / max(distance_sq, 1e-4);
        let ramp = clamp(dot(light.direction.xyz, -l_dir) * light.cone.x + light.cone.y, 0.0, 1.0);
        let strength = nDotL * falloff * ramp * ramp;
        if (strength <= 0.0) {
            continue;
        }
        let shadow = sampleShadow(
            MAX_DIRECTIONAL_LIGHTS + i, in.world_pos, surface_n, nDotL, sqrt(distance_sq),
        );
        let brdf = directBrdf(n, v, l_dir, nDotV, alpha_roughness, f0, diffuse_color);
        radiance = radiance + brdf * light.color.xyz * (strength * shadow);
    }

    // Image-based light: diffuse from the irradiance at the normal, specular
    // from the radiance around the reflection, blurred as the lobe widens,
    // scaled by the split-sum DFG terms (ADR-0435 §3).
    let fr = f0 * dfg.x + vec3<f32>(dfg.y);
    let env_irradiance = evalRadianceSh(n, 2.0 / 3.0, 0.25);
    let r_dir = reflect(-v, n);
    var env_reflected: vec3<f32>;
    if (scene_u.counts.z > 0u) {
        // At an explicit level, so the read needs no derivative.
        let level = perceptual_roughness * f32(scene_u.counts.z);
        env_reflected = textureSampleLevel(environment_map, clamped_sampler, r_dir, level).rgb
            * scene_u.headroom.y;
    } else {
        env_reflected = evalRadianceSh(
            r_dir,
            mix(1.0, 2.0 / 3.0, alpha_roughness),
            mix(1.0, 0.25, alpha_roughness),
        );
    }
    let env_spec = env_reflected * fr;
    let env_diff = env_irradiance * diffuse_color * (vec3<f32>(1.0) - fr);
    // A point in a crease sees less of the surroundings, and of a lamp as much as any.
    let open = 1.0 + in.factors.x * (open_sample.r - 1.0);
    radiance = radiance + env_diff * open + env_spec * openToReflection(nDotV, open, alpha_roughness);

    return vec4<f32>(encodedForTarget(radiance, acesFilmic(radiance)) * alpha, alpha);
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    return shadePremultiplied(in, is_front, sampledBase(in));
}

// What a cut-out reads of its texture, and how far past the first level, in levels, at most one.
struct CutoutTexel {
    base: vec4<f32>,
    past: f32,
}

// The texel of a cut-out. Which levels it is of decides what its alpha means, and how many texels
// long a sampler reads is the device's choice, so where the levels hold shares they are named here:
// two places along a pixel that is longer than wide on the texture, each of the level of half its
// length or of its width. The first level is of the image, and those after it are premultiplied.
fn cutoutTexel(in: VertexOut) -> CutoutTexel {
    let size = in.base_size;
    let across = dpdx(in.uv);
    let down = dpdy(in.uv);
    let steps = vec2<f32>(length(across * size), length(down * size));
    let long = max(steps.x, steps.y);
    let wide = min(steps.x, steps.y);
    let level = log2(max(max(0.5 * long, wide), 1.0));
    // Nothing for a pixel as long as wide, a quarter of it for one twice as long or more.
    let apart = select(down, across, steps.x > steps.y) * min(0.25, 0.5 * (1.0 - wide / max(long, 1e-6)));
    let near = 0.5 * (premultipliedBase(in, textureSampleLevel(base_color_tex, mat_sampler, in.uv - apart, 0.0))
        + premultipliedBase(in, textureSampleLevel(base_color_tex, mat_sampler, in.uv + apart, 0.0)));
    let far = 0.5 * (textureSampleLevel(base_color_tex, mat_sampler, in.uv - apart, max(level, 1.0))
        + textureSampleLevel(base_color_tex, mat_sampler, in.uv + apart, max(level, 1.0)));
    let past = min(level, 1.0);
    let sampled = sampledBase(in);
    if (in.factors.y > 1.5 && in.factors.y < 2.5) {
        return CutoutTexel(mix(near, far, past), past);
    }
    return CutoutTexel(sampled, 0.0);
}

struct CutoutShare {
    share: f32,
    // The way its alpha grows, one long, or nothing where it is the same all over the pixel.
    inward: vec2<f32>,
}

// The share of the pixel a cut-out covers, one where its alpha is at least the cutoff: a ramp a
// pixel wide about the place where it is. Where the alpha changes by more in a pixel than from the
// cutoff to nothing or to that of a full texel, the ramp ends there, so an empty texel covers
// nothing and a full one all of a pixel.
//
// The levels after the first hold that share as their alpha (`fs_covered` in
// mipmap_downsample.wgsl), so there the ramp goes from nothing to a full texel, and between the
// first two levels it is between the two. It takes derivatives, so it is called before any branch.
fn cutoutShare(in: VertexOut, texel: CutoutTexel) -> CutoutShare {
    // That of a full texel.
    let whole = in.base_color.a * in.color.a;
    let alpha = whole * texel.base.a;
    // Of this very pixel. A plain derivative may be that of one row and one column of the four pixels a
    // device shades together (Adreno), and says nothing where the edge crosses only the other row: then
    // neither of two surfaces that part a pixel knows its side.
    let toward = vec2<f32>(dpdxFine(alpha), dpdyFine(alpha));
    let change = length(toward);
    let cutoff = mix(in.factors.z, 0.5 * whole, texel.past);
    // The vertices may take a full texel past the cutoff within a pixel, and the ramp is as wide as that.
    let vertex_change = length(vec2<f32>(dpdxFine(whole), dpdyFine(whole)));
    let narrow = 2.0 * min(cutoff, max(whole - cutoff, 0.0)) + vertex_change;
    let ramp = mix(min(change, narrow), whole, texel.past);
    let there = select(0.0, 1.0, alpha >= cutoff);
    let share = select(there, clamp((alpha - cutoff) / ramp + 0.5, 0.0, 1.0), ramp > 1e-4 * whole);
    // The levels after the first know nothing of the vertices.
    let over = whole - in.factors.z;
    let let_through = select(select(0.0, 1.0, over >= 0.0), clamp(over / vertex_change + 0.5, 0.0, 1.0), vertex_change > 1e-6 * whole);
    // From a cutoff of nothing on, all of the surface is there. A ramp would end at its side, and a device that
    // picks the samples by their number (OpenGL) would leave out some of those there.
    let shown = select(share * mix(1.0, let_through, texel.past), 1.0, in.factors.z <= 0.0);
    return CutoutShare(shown, select(vec2<f32>(0.0), toward / change, change > 1e-6 * whole));
}

// How far past its edge a cut-out near by takes a sample, in pixels. Its place on the screen and that of a
// solid mesh along the same line are rounded in ways of their own, each to about 1/256 of a pixel or a
// texel, and a sample both miss shows what is behind them. One both take shows the nearer.
const CUTOUT_REACH: f32 = 0.03125;

// So past the first level, in shares of a pixel. What a sampler reads of two alphas that add up to one is rounded
// for each, and where the two come to less a threshold in between is reached by neither. The lowest threshold is
// 1/128, so an empty texel still covers nothing.
const CUTOUT_FAR_REACH: f32 = 0.00390625;

// Which of a pixel's four samples a cut-out covers, one for each: those whose threshold its share
// reaches. The thresholds of an edge and of the same edge from its other side add up to one, at every
// level, so what one surface leaves of a pixel its neighbour takes.
fn cutoutSamples(in: VertexOut, texel: CutoutTexel) -> vec4<f32> {
    let there = cutoutShare(in, texel);
    // An edge and its other side ask along one line, and one of them turns the answer round.
    let is_other = there.inward.x < 0.0 || (there.inward.x == 0.0 && there.inward.y < 0.0);
    let way = select(there.inward, -there.inward, is_other);
    // How far along it WebGPU has the four, from the middle of the pixel.
    let along = vec4<f32>(-0.125, 0.375, -0.375, 0.125) * way.x + vec4<f32>(-0.375, -0.125, 0.125, 0.375) * way.y;
    // At the first level a sample is there where the alpha at its place is.
    let edge = vec4<f32>(0.5) - along;
    // Past it as many are there as the share says, and the part of a sample left over is given to that
    // part of the pixels.
    let spread = (vec4<f32>(1.0, 2.0, 3.0, 4.0) - orderedShare(in.clip_pos.xy)) * 0.25;
    let threshold = mix(edge, spread, texel.past);
    let share = there.share + max(CUTOUT_REACH * (1.0 - texel.past), CUTOUT_FAR_REACH);
    let reached = vec4<f32>(share) >= select(threshold, 1.0 - threshold, is_other);
    return select(vec4<f32>(0.0), vec4<f32>(1.0), reached);
}

// The depth of a cut-out at the samples it covers, which the shader names: a device that is to turn an
// alpha into samples does it in a way of its own (ADR-0619).
@fragment
fn fs_cutout_depth(in: VertexOut) -> @builtin(sample_mask) u32 {
    let samples = cutoutSamples(in, cutoutTexel(in));
    return u32(dot(samples, vec4<f32>(1.0, 2.0, 4.0, 8.0)));
}

// So where a shader names no samples (WebGL2, an Intel card under Windows through Vulkan): the alpha
// says how many they are.
@fragment
fn fs_cutout_depth_by_alpha(in: VertexOut) -> @location(0) vec4<f32> {
    let samples = cutoutSamples(in, cutoutTexel(in));
    return vec4<f32>(0.0, 0.0, 0.0, dot(samples, vec4<f32>(0.25)));
}

// The light of a cut-out, where its depth stands. Another surface may lie at that depth in its
// holes, which the coverage tells apart.
@fragment
fn fs_cutout_light(in: VertexOut, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    let texel = cutoutTexel(in);
    let samples = cutoutSamples(in, texel);
    let shaded = shadePremultiplied(in, is_front, texel.base);
    if (!any(samples > vec4<f32>(0.0))) {
        discard;
    }
    return shaded;
}

// The share from which on the pixel at `at` is covered, one of sixteen in a square of four: of a wide
// surface covered in part, that part of its pixels is.
fn orderedShare(at: vec2<f32>) -> f32 {
    let place = vec2<u32>(at) & vec2<u32>(3u);
    let turn = place.x ^ place.y;
    let rank = ((turn & 1u) << 3u) | ((place.y & 1u) << 2u) | (turn & 2u) | (place.y >> 1u);
    return (f32(rank) + 0.5) / 16.0;
}

// A cut-out at one sample: a pixel is covered or not. Past the first level a pixel holds many
// texels, and is covered where its share is more than that of its place.
@fragment
fn fs_cutout(in: VertexOut, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    let texel = cutoutTexel(in);
    let share = cutoutShare(in, texel).share;
    let shaded = shadePremultiplied(in, is_front, texel.base);
    if (share < mix(0.5, orderedShare(in.clip_pos.xy), texel.past)) {
        discard;
    }
    return shaded;
}

// Both targets blend alike: `rgb` adds, `a` multiplies by what the source leaves
// uncovered (`WBOIT_ACCUM_FORMAT`, `WBOIT_WEIGHT_FORMAT`).
struct WboitOut {
    @location(0) accum: vec4<f32>,
    @location(1) weight: f32,
}

// A translucent instance's contribution to weighted blended order-independent
// transparency (McGuire and Bavoil 2013), with the depth weight the
// projective cards use, so the result does not depend on draw order.
@fragment
fn fs_wboit(in: VertexOut, @builtin(front_facing) is_front: bool) -> WboitOut {
    let pm = shadePremultiplied(in, is_front, sampledBase(in));
    let z = clamp(in.clip_pos.z, 0.0, 1.0);
    let one_minus_z = 1.0 - z * 0.9;
    let z_factor = one_minus_z * one_minus_z * one_minus_z;
    let weight = clamp(max(pm.a, 0.01) * 40.0 * z_factor, 1e-2, 3e2);

    var out: WboitOut;
    out.accum = vec4<f32>(pm.rgb * weight, clamp(pm.a, 0.0, 1.0));
    out.weight = pm.a * weight;
    return out;
}
