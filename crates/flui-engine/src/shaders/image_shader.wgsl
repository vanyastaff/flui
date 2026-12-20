// Tiled and affine-transformed `Shader::Image` over a rounded quad, a mesh's
// triangles, or a textured mesh whose vertices name the point the image is
// sampled at and a colour the sample is combined with (ADR-0457 §2).
// Prepended with `include/clip.wgsl`, `include/clip_table.wgsl`,
// `include/coverage.wgsl`, `blend_math.wgsl`, `cubic.wgsl` and
// `include/image_sample.wgsl`, whose range is bound at group 1, bindings 3 and 4.

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
    // The window's headroom over SDR white (`GpuReplay::output_headroom`).
    headroom: f32,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct ImageShaderUniforms {
    bounds: vec4<f32>,
    corner_radii: vec4<f32>,
    corner_radii_y: vec4<f32>,
    transform: vec4<f32>,
    transform_translate: vec4<f32>,
    // Inverse shader matrix mapping local `(x, y)` to image pixel `(img_x, img_y)`.
    inv_row0: vec4<f32>,
    inv_row1: vec4<f32>,
    // `[img_w, img_h, opacity, nearest]` where `nearest` is `1.0` at `FilterQuality::None`.
    image_meta: vec4<f32>,
    // `[u0, v0, u1, v1]` in the backing GPU texture (sub-rect for atlas entries).
    atlas_uv: vec4<f32>,
    // `[tile_x, tile_y, clip_id, bits]`: the `FLAG_*` bits below, and the
    // vertex blend mode's `BLEND_*` number in bits 8 to 15.
    flags: vec4<u32>,
}

// The trilinear chain is read (`FilterQuality::Medium` and `High` over a chain).
const FLAG_MIP_LOD: u32 = 1u;
// The image has a texture of its own, not a rectangle of an atlas page.
const FLAG_STANDALONE: u32 = 2u;
// A mesh's triangles are the coverage; the rounded box adds none.
const FLAG_MESH: u32 = 4u;
// A textured mesh's vertex colours combine with the sample by the vertex
// blend mode.
const FLAG_VERTEX_COLORS: u32 = 8u;
// `FilterQuality::High`: the Mitchell cubic of level zero where the draw
// magnifies along both axes.
const FLAG_BICUBIC: u32 = 16u;
const VERTEX_BLEND_SHIFT: u32 = 8u;

@group(1) @binding(0)
var<uniform> img_u: ImageShaderUniforms;

@group(1) @binding(1)
var img_tex: texture_2d<f32>;

@group(1) @binding(2)
var img_sampler: sampler;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    // Where the fragment lies, relative to the bounds' origin: the rounded
    // box's coverage reads it.
    @location(1) local_pos: vec2<f32>,
    // Where the image is sampled, in the same space: `local_pos`, or a
    // textured mesh's interpolated texture coordinate.
    @location(2) shader_pos: vec2<f32>,
    // A textured mesh's interpolated vertex colour, premultiplied.
    @location(3) vertex_color: vec4<f32>,
    // The viewport's headroom, handed on so the fragment stage binds no uniform
    // buffer for it: a device may allow only two per stage.
    @location(4) @interpolate(flat) headroom: f32,
}

fn tileCoord(t: f32, mode: u32) -> f32 {
    if (mode == 1u) {
        return t - floor(t);
    }
    if (mode == 2u) {
        let m = t - 2.0 * floor(t * 0.5);
        return 1.0 - abs(m - 1.0);
    }
    return clamp(t, 0.0, 1.0);
}

fn buildVertexOutput(local_pos: vec2<f32>) -> VertexOutput {
    let world_pos = mat2x2<f32>(img_u.transform.xy, img_u.transform.zw) * local_pos + img_u.transform_translate.xy;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    var out: VertexOutput;
    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.world_pos = world_pos;
    out.local_pos = local_pos;
    out.shader_pos = local_pos;
    out.vertex_color = vec4<f32>(1.0);
    out.headroom = viewport.headroom;
    return out;
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let ux = array<f32, 6>(0.0, 1.0, 0.0, 1.0, 1.0, 0.0);
    let uy = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    let unit = vec2<f32>(ux[vi], uy[vi]);
    let fringe_device = 1.5;
    let col0_len = max(length(img_u.transform.xy), 1e-6);
    let col1_len = max(length(img_u.transform.zw), 1e-6);
    let size_safe = max(img_u.bounds.zw, vec2<f32>(1e-6));
    let expand = vec2<f32>(fringe_device / col0_len, fringe_device / col1_len) / size_safe;
    let exp_pos = unit * (1.0 + 2.0 * expand) - expand;
    return buildVertexOutput(exp_pos * img_u.bounds.zw);
}

@vertex
fn vs_mesh(@location(0) unit: vec2<f32>) -> VertexOutput {
    return buildVertexOutput(unit * img_u.bounds.zw);
}

@vertex
fn vs_textured_mesh(
    @location(0) unit: vec2<f32>,
    @location(1) shader_point: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> VertexOutput {
    var out = buildVertexOutput(unit * img_u.bounds.zw);
    out.shader_pos = shader_point;
    out.vertex_color = color;
    return out;
}

// The texel of a tap at `index` along an axis of `size` texels under the tile
// mode `mode` (`0` clamp, `1` repeat, `2` mirror, `3` decal), or `-1` for a
// decal tap outside the image, which reads transparent.
fn tileTexel(index: i32, size: i32, mode: u32) -> i32 {
    if (mode == 1u) {
        return ((index % size) + size) % size;
    }
    if (mode == 2u) {
        let period = 2 * size;
        let m = ((index % period) + period) % period;
        return select(m, period - 1 - m, m >= size);
    }
    if (mode == 3u) {
        return select(index, -1, index < 0 || index >= size);
    }
    return clamp(index, 0, size - 1);
}

// The 4x4 Mitchell taps of level zero around image pixel `img_px`, each tiled
// by the shader's tile modes, read in the image's rectangle of the texture,
// passed through the image's range and premultiplied before it is weighed.
// Straight, as the sampler's read.
fn bicubicImage(img_px: vec2<f32>, img_size: vec2<f32>, headroom: f32) -> vec4<f32> {
    let tex_size = vec2<f32>(textureDimensions(img_tex, 0));
    let origin = vec2<i32>(round(img_u.atlas_uv.xy * tex_size));
    let size = vec2<i32>(img_size);
    let position = img_px - vec2<f32>(0.5);
    let cell = floor(position);
    let base = vec2<i32>(cell);
    let t = position - cell;
    let wx = mitchell_weights(t.x, MITCHELL_B, MITCHELL_C);
    let wy = mitchell_weights(t.y, MITCHELL_B, MITCHELL_C);
    var sum = vec4<f32>(0.0);
    for (var j = 0; j < 4; j = j + 1) {
        let ty = tileTexel(base.y + j - 1, size.y, img_u.flags.y);
        var row = vec4<f32>(0.0);
        for (var i = 0; i < 4; i = i + 1) {
            let tx = tileTexel(base.x + i - 1, size.x, img_u.flags.x);
            if (tx >= 0 && ty >= 0) {
                let coord = origin + vec2<i32>(tx, ty);
                let texel = image_sample(
                    textureLoad(img_tex, coord, 0),
                    (vec2<f32>(coord) + vec2<f32>(0.5)) / tex_size,
                    img_sampler,
                    headroom,
                );
                row = row + vec4<f32>(texel.rgb * texel.a, texel.a) * wx[i];
            }
        }
        sum = sum + row * wy[j];
    }
    let premultiplied = clamp_premultiplied(sum);
    return unpremultiply(premultiplied);
}

fn unpremultiply(pm: vec4<f32>) -> vec4<f32> {
    if (pm.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(pm.rgb / pm.a, pm.a);
}

fn bilinearLevelPremul(
    level_px: vec2<f32>,
    level: i32,
    origin: vec2<i32>,
    size: vec2<i32>,
    tex_size: vec2<f32>,
    headroom: f32,
) -> vec4<f32> {
    let map_lod = image_gain_map_lod(vec2<f32>(size));
    let position = level_px - vec2<f32>(0.5);
    let cell = floor(position);
    let base = vec2<i32>(cell);
    let weight = position - cell;
    var rows = array<vec4<f32>, 2>(vec4<f32>(0.0), vec4<f32>(0.0));
    for (var j = 0; j < 2; j = j + 1) {
        let ty = tileTexel(base.y + j, size.y, img_u.flags.y);
        var taps = array<vec4<f32>, 2>(vec4<f32>(0.0), vec4<f32>(0.0));
        if (ty >= 0) {
            for (var i = 0; i < 2; i = i + 1) {
                let tx = tileTexel(base.x + i, size.x, img_u.flags.x);
                if (tx >= 0) {
                    let coord = origin + vec2<i32>(tx, ty);
                    let texel = image_sample_lod(
                        textureLoad(img_tex, coord, level),
                        (vec2<f32>(coord) + vec2<f32>(0.5)) / tex_size,
                        img_sampler,
                        headroom,
                        map_lod,
                    );
                    taps[i] = vec4<f32>(texel.rgb * texel.a, texel.a);
                }
            }
        }
        rows[j] = mix(taps[0], taps[1], weight.x);
    }
    return mix(rows[0], rows[1], weight.y);
}

fn bilinearImage(img_px: vec2<f32>, img_size: vec2<f32>, headroom: f32) -> vec4<f32> {
    let tex_size = vec2<f32>(textureDimensions(img_tex, 0));
    let origin = vec2<i32>(round(img_u.atlas_uv.xy * tex_size));
    let size = max(vec2<i32>(img_size), vec2<i32>(1));
    return unpremultiply(bilinearLevelPremul(img_px, 0, origin, size, tex_size, headroom));
}

fn trilinearImage(
    raw_uv: vec2<f32>,
    dpx_dx: vec2<f32>,
    dpx_dy: vec2<f32>,
    img_size: vec2<f32>,
    headroom: f32,
) -> vec4<f32> {
    let len_x = length(dpx_dx);
    let len_y = length(dpx_dy);
    let p_max = max(len_x, len_y);
    let p_min = max(min(len_x, len_y), 1e-6);
    let aniso = clamp(ceil(p_max / p_min - 0.05), 1.0, 4.0);
    let n_samples = select(1, i32(aniso), p_max > 1.0);
    let raw_lod = max(log2(max(p_max / f32(n_samples), 1.0)), 0.0);
    let max_level = max(i32(textureNumLevels(img_tex)) - 1, 0);
    let lod = clamp(raw_lod, 0.0, f32(max_level));
    let l0 = i32(floor(lod));
    let l1 = min(l0 + 1, max_level);
    let mip_t = lod - f32(l0);
    let size_l0 = max(vec2<i32>(textureDimensions(img_tex, l0)), vec2<i32>(1));
    let tex_l0 = vec2<f32>(size_l0);
    let size_l1 = max(vec2<i32>(textureDimensions(img_tex, l1)), vec2<i32>(1));
    let tex_l1 = vec2<f32>(size_l1);
    let major_uv = select(dpx_dy, dpx_dx, len_x >= len_y) / img_size;
    var acc = vec4<f32>(0.0);
    for (var s = 0; s < n_samples; s = s + 1) {
        let offset = (f32(s) + 0.5) / f32(n_samples) - 0.5;
        let sample_uv = raw_uv + major_uv * offset;
        var c = bilinearLevelPremul(sample_uv * tex_l0, l0, vec2<i32>(0), size_l0, tex_l0, headroom);
        if (mip_t > 0.0 && l1 != l0) {
            let c1 = bilinearLevelPremul(sample_uv * tex_l1, l1, vec2<i32>(0), size_l1, tex_l1, headroom);
            c = mix(c, c1, mip_t);
        }
        acc = acc + c;
    }
    return unpremultiply(acc / f32(n_samples));
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let centered_pos = in.local_pos - img_u.bounds.zw * 0.5;
    let canvas_pt = in.shader_pos + img_u.bounds.xy;
    let img_px = vec2<f32>(
        img_u.inv_row0.x * canvas_pt.x + img_u.inv_row0.y * canvas_pt.y + img_u.inv_row0.z,
        img_u.inv_row1.x * canvas_pt.x + img_u.inv_row1.y * canvas_pt.y + img_u.inv_row1.z,
    );
    // wgsl-uniformity: the derivatives are taken before `clipAlphaFromTable`,
    // which branches on the fragment and may `discard`, before the box's field,
    // which branches per fragment, and before any branch below.
    let box_derivatives = screenDerivatives(centered_pos);
    let dpx_dx = dpdx(img_px);
    let dpx_dy = dpdy(img_px);
    let clip_alpha = clipAlphaFromTable(in.clip_position.xy, in.world_pos, img_u.flags.z);
    var box_alpha = 1.0;
    if ((img_u.flags.w & FLAG_MESH) == 0u) {
        box_alpha = ellipticalRoundedBoxCoverage(
            centered_pos,
            box_derivatives,
            img_u.bounds.zw * 0.5,
            img_u.corner_radii,
            img_u.corner_radii_y,
        );
    }

    let use_mip_lod = (img_u.flags.w & FLAG_MIP_LOD) != 0u;
    let is_standalone = (img_u.flags.w & FLAG_STANDALONE) != 0u;

    let img_size = max(img_u.image_meta.xy, vec2<f32>(1.0));
    let raw_uv = img_px / img_size;

    var decal_mask: f32 = 1.0;
    if (img_u.flags.x == 3u && (raw_uv.x < 0.0 || raw_uv.x > 1.0)) {
        decal_mask = 0.0;
    }
    if (img_u.flags.y == 3u && (raw_uv.y < 0.0 || raw_uv.y > 1.0)) {
        decal_mask = 0.0;
    }

    let tiled_uv = vec2<f32>(
        tileCoord(raw_uv.x, img_u.flags.x),
        tileCoord(raw_uv.y, img_u.flags.y),
    );
    // Sub-rect atlas entries clamp half a texel inside the tile to prevent neighbour bleed;
    // standalone textures skip half-texel clamping along Repeat axes.
    let half_texel = vec2<f32>(0.5) / img_size;
    let clamp_lo = select(half_texel, vec2<f32>(0.0), vec2<bool>(is_standalone && img_u.flags.x == 1u, is_standalone && img_u.flags.y == 1u));
    let clamp_hi = vec2<f32>(1.0) - clamp_lo;
    let mapped_uv = clamp(tiled_uv, clamp_lo, clamp_hi);
    let final_uv = mix(img_u.atlas_uv.xy, img_u.atlas_uv.zw, mapped_uv);
    let use_nearest = img_u.image_meta.w != 0.0;
    var sampled: vec4<f32>;
    if (use_nearest) {
        sampled = image_sample(
            textureSampleLevel(img_tex, img_sampler, final_uv, 0.0),
            final_uv,
            img_sampler,
            in.headroom,
        );
    } else if ((img_u.flags.w & FLAG_BICUBIC) != 0u && magnifies_for_cubic(dpx_dx, dpx_dy)) {
        sampled = bicubicImage(img_px, img_size, in.headroom);
    } else if (use_mip_lod) {
        // The gradients of the image's pixel before it is tiled, so a repeat's
        // wrap is no step in the footprint, filtered premultiplied with up to 4x
        // anisotropy along the major axis.
        sampled = trilinearImage(raw_uv, dpx_dx, dpx_dy, img_size, in.headroom);
    } else {
        sampled = bilinearImage(img_px, img_size, in.headroom);
    }

    if ((img_u.flags.w & FLAG_VERTEX_COLORS) != 0u) {
        // The sample is the source, the vertex colour the destination, both
        // premultiplied; the result is straight again for the coverage fold.
        let source = vec4<f32>(sampled.rgb * sampled.a, sampled.a);
        let mode = (img_u.flags.w >> VERTEX_BLEND_SHIFT) & 255u;
        let combined = clamp_premultiplied(blend_porter_duff(mode, source, in.vertex_color, true));
        sampled = select(vec4<f32>(0.0), vec4<f32>(combined.rgb / combined.a, combined.a), combined.a > 0.0);
    }
    sampled.a = sampled.a * img_u.image_meta.z;

    var shaded: ShadedFragment;
    shaded.color = sampled;
    shaded.coverage = box_alpha * clip_alpha * decal_mask;
    return shaded;
}
