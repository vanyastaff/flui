// Tiled and affine-transformed `Shader::Image` rounded-quad shader.
// Prepended with `common/clip.wgsl`, `common/clip_table.wgsl`, `common/coverage.wgsl`.

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct ImageShaderUniforms {
    bounds: vec4<f32>,
    corner_radii: vec4<f32>,
    transform: vec4<f32>,
    transform_translate: vec4<f32>,
    // Inverse shader matrix mapping local `(x, y)` to image pixel `(ix, iy)`.
    inv_row0: vec4<f32>,
    inv_row1: vec4<f32>,
    // `[img_w, img_h, opacity, 0]`
    image_meta: vec4<f32>,
    // `[u0, v0, u1, v1]` in the backing GPU texture (sub-rect for atlas entries).
    atlas_uv: vec4<f32>,
    // `[tile_x, tile_y, clip_id, is_mesh]`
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

fn vertexStageIndex(vi: u32) -> VertexOutput {
    let ux = array<f32, 6>(0.0, 1.0, 0.0, 1.0, 1.0, 0.0);
    let uy = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    let unit = vec2<f32>(ux[vi], uy[vi]);
    let local_pos = unit * img_u.bounds.zw;
    let local_abs = local_pos + img_u.bounds.xy;
    let world_pos = mat2x2<f32>(img_u.transform.xy, img_u.transform.zw) * local_abs + img_u.transform_translate.xy;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    var out: VertexOutput;
    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.world_pos = world_pos;
    out.local_pos = local_pos;
    return out;
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    return vertexStageIndex(vi);
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let centered_pos = (in.local_pos / img_u.bounds.zw - 0.5) * img_u.bounds.zw;
    let dist = sdRoundedBox(centered_pos, img_u.bounds.zw * 0.5, img_u.corner_radii);
    let box_alpha = sdfToAlpha(
        dist,
        centered_pos,
        sdRoundedBoxNormal(centered_pos, img_u.bounds.zw * 0.5, img_u.corner_radii),
    );
    let clip_alpha = clipAlphaFromTable(in.clip_position.xy, in.world_pos, img_u.flags.z);

    let canvas_pt = in.local_pos + img_u.bounds.xy;
    let img_px = vec2<f32>(
        img_u.inv_row0.x * canvas_pt.x + img_u.inv_row0.y * canvas_pt.y + img_u.inv_row0.z,
        img_u.inv_row1.x * canvas_pt.x + img_u.inv_row1.y * canvas_pt.y + img_u.inv_row1.z,
    );
    let dpx_dx = dpdx(img_px);
    let dpx_dy = dpdy(img_px);
    let max_footprint_sq = max(dot(dpx_dx, dpx_dx), dot(dpx_dy, dpx_dy));
    let mip_lod = select(0.0, max(0.5 * log2(max(max_footprint_sq, 1e-8)), 0.0), img_u.flags.w == 1u);

    let img_size = max(img_u.image_meta.xy, vec2<f32>(1.0));
    let raw_uv = img_px / img_size;

    var decal_mask: f32 = 1.0;
    if (img_u.flags.x == 3u && (raw_uv.x < 0.0 || raw_uv.x > 1.0)) {
        decal_mask = 0.0;
    }
    if (img_u.flags.y == 3u && (raw_uv.y < 0.0 || raw_uv.y > 1.0)) {
        decal_mask = 0.0;
    }

    let half_texel = vec2<f32>(0.5) / img_size;
    let mapped_uv = clamp(
        vec2<f32>(
            tileCoord(raw_uv.x, img_u.flags.x),
            tileCoord(raw_uv.y, img_u.flags.y),
        ),
        half_texel,
        vec2<f32>(1.0) - half_texel,
    );
    let final_uv = mix(img_u.atlas_uv.xy, img_u.atlas_uv.zw, mapped_uv);
    var sampled = textureSampleLevel(img_tex, img_sampler, final_uv, mip_lod);
    sampled.a = sampled.a * img_u.image_meta.z;

    var shaded: ShadedFragment;
    shaded.color = sampled;
    shaded.coverage = box_alpha * clip_alpha * decal_mask;
    return shaded;
}
