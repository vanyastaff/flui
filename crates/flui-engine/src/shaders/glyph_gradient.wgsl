// Instanced glyph shader of a text with a gradient (ADR-0509 §5).
//
// Its quads are `glyph_instanced.wgsl`'s, read off the same pages, and one without
// GLYPH_GRADIENT in its page lane is drawn as that shader draws it: a word in a colour of
// its own, or an emoji, stands among the glyphs a gradient fills and in one draw with them.
// A quad with that bit carries, where its colour stands, the place of its corner in the box
// the gradient is laid over, the index of the gradient's header among the stops
// (`GradientHeader`, `record/effects/gradient_header.rs`) and an alpha.

struct VertexInput {
    @location(0) position: vec2<f32>,  // Unit quad corner [0, 1]
}

struct InstanceInput {
    @location(2) dst_rect: vec4<f32>,             // [x, y, width, height] in device or canonical MSDF texels
    @location(3) atlas: vec4<f32>,                // [u, v, page (`GlyphPage`), msdf edge bias in texels]
    @location(4) color: vec4<f32>,                // straight-alpha [r, g, b, a], or [place x, place y, header, a]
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
    @location(6) place: vec2<f32>,                 // in the gradient's box
    @location(7) @interpolate(flat) box_size: vec2<f32>,
    @location(8) @interpolate(flat) ramp: vec3<u32>, // [flags, stop count, first stop]
    @location(9) @interpolate(flat) geometry: vec4<f32>,
    @location(10) @interpolate(flat) focal: vec4<f32>,
    @location(11) clip_place: vec2<f32>,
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

    if ((page & GLYPH_GRADIENT) != 0u) {
        let gradient = gradientHeader(u32(instance.color.z));
        out.place = instance.color.xy + vertex.position * size * gradient.scale;
        out.box_size = gradient.box_size;
        out.ramp = gradient.ramp;
        out.geometry = gradient.geometry;
        out.focal = gradient.focal;
    }

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv_fwidth = fwidth(in.uv);
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);
    var color = in.color;
    if ((in.page & GLYPH_GRADIENT) != 0u) {
        let gradient = GradientHeader(1.0, in.box_size, in.ramp, in.geometry, in.focal);
        color = gradientColorAt(gradient, in.place, in.position.xy);
        color.a = color.a * in.color.a;
    }
    let ink = glyphInColor(in.page, in.uv, uv_fwidth, in.edge_bias, color);
    return vec4<f32>(ink.rgb, ink.a * clip_alpha);
}
