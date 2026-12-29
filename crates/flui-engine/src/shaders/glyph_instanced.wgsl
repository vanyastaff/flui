// Letters of ordinary text: quads on whole device pixels, a texel of the atlas to a pixel, where
// bilinear and nearest agree. A glyph a map places is `glyph_placed.wgsl`'s.

struct VertexInput {
    @location(0) position: vec2<f32>,  // Unit quad corner [0, 1]
}

struct InstanceInput {
    @location(2) at: vec2<f32>,               // left top, in device pixels
    @location(3) size_and_texel: vec4<u32>,   // [width, height, u, v]
    @location(4) color: vec2<u32>,            // `letterColor`
    @location(5) page_and_clip: u32,          // `letterPage`, `letterClip`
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
    let across = vertex.position * vec2<f32>(instance.size_and_texel.xy);
    let world_pos = instance.at + across;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;
    out.position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);

    let page = letterPage(instance.page_and_clip);
    let clip_id = letterClip(instance.page_and_clip);
    out.uv = (vec2<f32>(instance.size_and_texel.zw) + across) / glyphPageSize(page);
    out.page = page;
    out.color = letterColor(instance.color, instance.page_and_clip);
    out.world_pos = world_pos;
    out.clip_place = placeInClip(clip_id, world_pos);
    out.clip_id = clip_id;
    return out;
}

fn glyphFragment(in: VertexOutput) -> GlyphFragment {
    let uv_fwidth = fwidth(in.uv);
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);
    return GlyphFragment(in.page, in.uv, uv_fwidth, 0.0, in.color, clip_alpha);
}
