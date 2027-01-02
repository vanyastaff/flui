// The letters of `glyph_instanced.wgsl` for painter's-order early-Z
// pass 2: no affine matrix multiply, hardware early-Z depth test
// (`LessEqual`); its clip slot and scissor ride in the instance (ADR-0427 §3).
// Its glyphs are read off the atlas as `glyph_instanced.wgsl` reads them
// (`include/glyph_page.wgsl`).

struct VertexInput {
    @location(0) position: vec2<f32>,
}

struct InstanceInput {
    @location(2) at: vec2<f32>,             // left top, in device pixels
    @location(3) size_and_texel: vec4<u32>, // [width, height, u, v]
    @location(4) color: vec2<u32>,          // `letterColor`
    @location(5) page_and_clip: u32,        // `letterPage`, `letterClip`
    @location(6) depth_z: f32,
    @location(7) scissor: vec2<u32>,        // `pack_texel_scissor`
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) page: u32,
    @location(3) world_pos: vec2<f32>,
    @location(4) @interpolate(flat) clip_id: u32,
    @location(5) clip_place: vec2<f32>,
}

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;
    let size = vec2<f32>(instance.size_and_texel.xy);
    let world_pos = clampToTexelScissor(
        instance.at + vertex.position * size,
        instance.scissor,
        viewport.root_origin,
    );
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;
    out.position = vec4<f32>(clip_x, clip_y, instance.depth_z, 1.0);

    let page = letterPage(instance.page_and_clip);
    let clip_id = letterClip(instance.page_and_clip);
    out.uv = (vec2<f32>(instance.size_and_texel.zw) + world_pos - instance.at) / glyphPageSize(page);
    out.world_pos = world_pos;
    out.clip_place = placeInClip(clip_id, world_pos);
    out.clip_id = clip_id;
    out.page = page;
    out.color = letterColor(instance.color, instance.page_and_clip);
    return out;
}

fn glyphFragment(in: VertexOutput) -> GlyphFragment {
    let uv_fwidth = fwidth(in.uv);
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);
    return GlyphFragment(in.page, in.uv, uv_fwidth, 0.0, in.color, clip_alpha);
}
