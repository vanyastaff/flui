// Instanced glyph shader of a text with a gradient (ADR-0509 §5).
//
// Its quads are `glyph_instanced.wgsl`'s, read off the same pages, and one without
// GLYPH_GRADIENT in its page lane is drawn as that shader draws it: a word in a colour of
// its own, or an emoji, stands among the glyphs a gradient fills and in one draw with them.
// A quad with that bit carries, where its colour stands, the place of its corner in the box
// the gradient is laid over, the index of the gradient's header among the stops
// (`GlyphGradient`, `record/effects/glyph_gradient.rs`) and an alpha.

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
    out.clip_id = instance.clip_id;
    out.edge_bias = instance.atlas.w;

    if ((page & GLYPH_GRADIENT) != 0u) {
        // Two stops of the table: [scale, box width, box height, flags],
        // [stop count, stops back, 0, 0], the kind's geometry, a radial's focal circle.
        let header = u32(instance.color.z);
        let first = gradientStopTexel(header * 2u);
        let second = gradientStopTexel(header * 2u + 1u);
        out.place = instance.color.xy + vertex.position * size * first.x;
        out.box_size = first.yz;
        out.ramp = vec3<u32>(u32(first.w), u32(second.x), header - u32(second.y));
        out.geometry = gradientStopTexel(header * 2u + 2u);
        out.focal = gradientStopTexel(header * 2u + 3u);
    }

    return out;
}

// The colour the gradient has at `place` in its box, straight alpha.
//
// Ink outside the box takes the colour of the nearest place in it. That place is kept off
// the box's edges by a share of its size, since a box's far edge is where a gradient that
// repeats begins again and one that is cut off ends.
fn gradientColorAt(in: VertexOutput) -> vec4<f32> {
    let edge = in.box_size * 0.00006103515625;
    let place = clamp(in.place, edge, in.box_size - edge);
    let flags = in.ramp.x;
    let kind = (flags >> 5u) & 3u;
    var along = vec2<f32>(0.0, 1.0);
    if (kind == 0u) {
        along.x = linearParameter(place, in.geometry.xyz);
    } else if (kind == 1u) {
        along = radialParameter(place, in.geometry.xy, in.geometry.z, in.focal);
    } else {
        along.x = sweepParameter(place - in.geometry.xy, in.geometry.zw);
    }
    let parameter = tiledParameter(along.x, along.y, flags & 3u);
    let color = interpolateGradientInSpace(
        parameter.x,
        in.ramp.y,
        in.ramp.z,
        gradientEncoding(flags),
        in.position.xy,
    );
    return vec4<f32>(color.rgb, color.a * parameter.y);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv_fwidth = fwidth(in.uv);
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id);
    var color = in.color;
    if ((in.page & GLYPH_GRADIENT) != 0u) {
        color = gradientColorAt(in);
        color.a = color.a * in.color.a;
    }
    let ink = glyphInColor(in.page, in.uv, uv_fwidth, in.edge_bias, color);
    return vec4<f32>(ink.rgb, ink.a * clip_alpha);
}
