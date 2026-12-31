// Glyphs that a map of their own places, read off a mask, a colour image or a distance field: turned,
// stretched and large text, and what a paragraph holds beside it.
// One quad per rasterised glyph, sampled from the glyph atlas (`include/glyph_page.wgsl`):
// a coverage page (R8, tinted by the instance colour) and a colour page (RGBA8, emoji
// and colour bitmap faces, drawn as-is under the instance alpha, or as a
// silhouette: their alpha tinted by the instance colour, for a text shadow).
//
// Under a uniform CTM a glyph is drawn 1:1 on integer device pixels, where
// bilinear and nearest agree texel for texel; under a rotated or anisotropic
// CTM the quad is resampled and bilinear keeps it from shimmering. The
// per-instance SDF clip is the same `clipAlpha` every other instanced primitive
// evaluates, prepended from `include/clip.wgsl`.

struct VertexInput {
    @location(0) position: vec2<f32>,  // Unit quad corner [0, 1]
}

struct InstanceInput {
    @location(2) dst_rect: vec4<f32>,             // [x, y, width, height] in device texels or those of the field
    @location(3) atlas: vec4<f32>,                // [u, v, page (`GlyphPage`), msdf edge bias in texels]
    @location(4) color: vec4<f32>,                // straight-alpha [r, g, b, a]
    @location(5) transform: vec4<f32>,            // 2x2 linear part [a, b, c, d], column-major
    @location(6) origin: vec3<f32>,               // device translation [tx, ty, z]
    @location(7) clip_id: u32,                    // index into @group(2) clip_table (0 = unclipped)
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) page: u32,
    @location(3) world_pos: vec2<f32>,
    @location(4) @interpolate(flat) clip_id: u32,
    @location(5) @interpolate(flat) edge_bias: f32,
    @location(6) clip_place: vec2<f32>,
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

    let size = instance.dst_rect.zw;
    let local = instance.dst_rect.xy + vertex.position * size;
    // Column-major [a, b, c, d]: device = M * local + origin.
    let world_pos = vec2<f32>(
        instance.transform.x * local.x + instance.transform.z * local.y,
        instance.transform.y * local.x + instance.transform.w * local.y,
    ) + instance.origin.xy;

    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;
    out.position = vec4<f32>(clip_x, clip_y, instance.origin.z, 1.0);

    let page = u32(instance.atlas.z);
    // The quad covers `size` texels starting at the atlas origin.
    out.uv = (instance.atlas.xy + vertex.position * size) / glyphPageSize(page);
    out.page = page;
    out.color = instance.color;

    out.world_pos = world_pos;
    out.clip_place = placeInClip(instance.clip_id, world_pos);
    out.clip_id = instance.clip_id;
    out.edge_bias = instance.atlas.w;

    return out;
}

fn glyphFragment(in: VertexOutput) -> GlyphFragment {
    let uv_fwidth = fwidth(in.uv);
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);
    return GlyphFragment(in.page, in.uv, uv_fwidth, in.edge_bias, in.color, clip_alpha);
}
