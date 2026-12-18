// Tiled and affine-transformed `Shader::Image` rounded-quad shader.
// Prepended with `include/clip.wgsl`, `include/clip_table.wgsl`, `include/coverage.wgsl`
// and `include/image_sample.wgsl`, whose range is bound at group 1, bindings 3 and 4.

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
    // `[img_w, img_h, opacity, 0]`
    image_meta: vec4<f32>,
    // `[u0, v0, u1, v1]` in the backing GPU texture (sub-rect for atlas entries).
    atlas_uv: vec4<f32>,
    // `[tile_x, tile_y, clip_id, bit0: use_mip_lod | bit1: is_standalone | bit2: is_mesh]`
    flags: vec4<u32>,
}

@group(1) @binding(0)
var<uniform> img_u: ImageShaderUniforms;

@group(1) @binding(1)
var img_tex: texture_2d<f32>;

@group(1) @binding(2)
var img_sampler: sampler;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    @location(1) local_pos: vec2<f32>,
    // The viewport's headroom, handed on so the fragment stage binds no uniform
    // buffer for it: a device may allow only two per stage.
    @location(2) @interpolate(flat) headroom: f32,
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

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let centered_pos = in.local_pos - img_u.bounds.zw * 0.5;
    let canvas_pt = in.local_pos + img_u.bounds.xy;
    let img_px = vec2<f32>(
        img_u.inv_row0.x * canvas_pt.x + img_u.inv_row0.y * canvas_pt.y + img_u.inv_row0.z,
        img_u.inv_row1.x * canvas_pt.x + img_u.inv_row1.y * canvas_pt.y + img_u.inv_row1.z,
    );
    // Hoist derivatives above `clipAlphaFromTable` (which branches and may
    // `discard`) and the box's field, which branches per fragment.
    let box_derivatives = screenDerivatives(centered_pos);
    let dpx_dx = dpdx(img_px);
    let dpx_dy = dpdy(img_px);
    let clip_alpha = clipAlphaFromTable(in.clip_position.xy, in.world_pos, img_u.flags.z);
    let raw_box_alpha = ellipticalRoundedBoxCoverage(
        centered_pos,
        box_derivatives,
        img_u.bounds.zw * 0.5,
        img_u.corner_radii,
        img_u.corner_radii_y,
    );
    let box_alpha = select(raw_box_alpha, 1.0, (img_u.flags.w & 4u) != 0u);

    let max_footprint_sq = max(dot(dpx_dx, dpx_dx), dot(dpx_dy, dpx_dy));
    let use_mip_lod = (img_u.flags.w & 1u) != 0u;
    let is_standalone = (img_u.flags.w & 2u) != 0u;
    let mip_lod = select(0.0, max(0.5 * log2(max(max_footprint_sq, 1e-8)), 0.0), use_mip_lod);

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
    var sampled = image_sample(
        textureSampleLevel(img_tex, img_sampler, final_uv, mip_lod),
        final_uv,
        img_sampler,
        in.headroom,
    );
    sampled.a = sampled.a * img_u.image_meta.z;

    var shaded: ShadedFragment;
    shaded.color = sampled;
    shaded.coverage = box_alpha * clip_alpha * decal_mask;
    return shaded;
}
