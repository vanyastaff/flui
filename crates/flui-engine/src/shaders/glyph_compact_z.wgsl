// Compact 60-byte axis-aligned glyph shader for painter's-order early-Z
// pass 2: no affine matrix multiply, hardware early-Z depth test
// (`LessEqual`); its clip slot and scissor ride in the instance (ADR-0427 §3).

struct VertexInput {
    @location(0) position: vec2<f32>,
}

struct InstanceInput {
    @location(2) dst_rect: vec4<f32>, // [x, y, w, h] in device pixels
    @location(3) atlas_z: vec4<f32>,  // [u, v, page, z]
    @location(4) color: vec4<f32>,    // straight-alpha [r, g, b, a]
    @location(5) clip_id: u32,        // index into @group(2) clip_table (0 = unclipped)
    @location(6) scissor: vec2<u32>,  // `pack_texel_scissor`
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) page: u32,
    @location(3) world_pos: vec2<f32>,
    @location(4) @interpolate(flat) clip_id: u32,
}

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

@group(1) @binding(0)
var mask_page: texture_2d<f32>;

@group(1) @binding(1)
var color_page: texture_2d<f32>;

@group(1) @binding(2)
var atlas_sampler: sampler;

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;
    let size = instance.dst_rect.zw;
    let world_pos = clampToTexelScissor(
        instance.dst_rect.xy + vertex.position * size,
        instance.scissor,
        viewport.root_origin,
    );
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;
    out.position = vec4<f32>(clip_x, clip_y, instance.atlas_z.w, 1.0);

    let page = u32(instance.atlas_z.z);
    let page_size = select(textureDimensions(color_page), textureDimensions(mask_page), page == 0u);
    out.uv = (instance.atlas_z.xy + world_pos - instance.dst_rect.xy) / vec2<f32>(page_size);
    out.world_pos = world_pos;
    out.clip_id = instance.clip_id;
    out.page = page;
    out.color = instance.color;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv_fwidth = fwidth(in.uv);
    // The clip takes derivatives too: resolved before the branch on the page.
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id);
    if (in.page == 0u) {
        let coverage = textureSampleLevel(mask_page, atlas_sampler, in.uv, 0.0).r;
        return vec4<f32>(in.color.rgb, in.color.a * coverage * clip_alpha);
    } else if (in.page == 1u) {
        let texel = textureSampleLevel(color_page, atlas_sampler, in.uv, 0.0);
        return vec4<f32>(texel.rgb, texel.a * in.color.a * clip_alpha);
    } else if (in.page == 3u) {
        let texel = textureSampleLevel(color_page, atlas_sampler, in.uv, 0.0);
        let sd = max(min(texel.r, texel.g), min(max(texel.r, texel.g), texel.b)) - 0.5;
        let unit_range = vec2<f32>(4.0) / vec2<f32>(textureDimensions(color_page));
        let screen_tex_size = vec2<f32>(1.0) / max(uv_fwidth, vec2<f32>(1e-6));
        let screen_px_range = max(0.5 * dot(unit_range, screen_tex_size), 1.0);
        let coverage = clamp(sd * screen_px_range + 0.5, 0.0, 1.0);
        return vec4<f32>(in.color.rgb, in.color.a * coverage * clip_alpha);
    } else {
        let texel = textureSampleLevel(color_page, atlas_sampler, in.uv, 0.0);
        return vec4<f32>(in.color.rgb, in.color.a * texel.a * clip_alpha);
    }
}
