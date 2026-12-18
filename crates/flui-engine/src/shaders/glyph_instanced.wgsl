// Instanced glyph shader.
//
// One quad per rasterised glyph, sampled from the glyph atlas: a coverage
// page (R8, tinted by the instance colour) and a colour page (RGBA8, emoji
// and colour bitmap faces, drawn as-is under the instance alpha, or as a
// silhouette: their alpha tinted by the instance colour, for a text shadow).
// The atlas texel origin arrives in texels and is normalised here against
// the bound page's dimensions, so an atlas that grew after the instance was
// recorded still samples the right texels (allocations keep their place on a
// grow).
//
// Sampling is bilinear (`atlas_sampler` for coverage masks, MSDF fields, and
// silhouettes; 4-tap premultiplied `sampleColorGlyph` for `page == 1u` colour
// glyphs so transparent atlas gutters never darken resampled colour edges).
// Under a uniform CTM a glyph is drawn 1:1 on integer device pixels, where
// bilinear and nearest agree texel for texel; under a rotated or anisotropic
// CTM the quad is resampled and bilinear keeps it from shimmering. The
// per-instance SDF clip is the same `clipAlpha` every other instanced primitive
// evaluates, prepended from `include/clip.wgsl`.
//
// The page lane's two low bits name the page kind; bit 2 (`4u`) marks a mask
// or MSDF glyph drawn as a text shadow's silhouette, whose coverage is not
// corrected: its blur and its colour come later than the blend the
// correction is for. Every other mask and MSDF coverage goes through
// `glyph_coverage` (`include/glyph_coverage.wgsl`, ADR-0471 §1).

// The distance range, in texels, every MSDF slot is generated with:
// `GlyphContent::MSDF_PX_RANGE` (`msdf_px_range_matches_the_atlas`).
const MSDF_PX_RANGE: f32 = 4.0;

struct VertexInput {
    @location(0) position: vec2<f32>,  // Unit quad corner [0, 1]
}

struct InstanceInput {
    @location(2) dst_rect: vec4<f32>,             // [x, y, width, height] in device or canonical MSDF texels
    @location(3) atlas: vec4<f32>,                // [u, v, page (0 mask / 1 colour / 2 colour silhouette / 3 msdf, + 4 uncorrected), msdf edge bias in texels]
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
    var page_size: vec2<u32>;
    if ((page & 3u) == 0u) {
        page_size = textureDimensions(mask_page);
    } else {
        page_size = textureDimensions(color_page);
    }
    // The quad covers `size` texels starting at the atlas origin.
    out.uv = (instance.atlas.xy + vertex.position * size) / vec2<f32>(page_size);
    out.page = page;
    out.color = instance.color;

    out.world_pos = world_pos;
    out.clip_id = instance.clip_id;
    out.edge_bias = instance.atlas.w;

    return out;
}

fn sampleColorGlyph(uv: vec2<f32>) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(color_page, 0));
    let max_coord = max(dims - vec2<i32>(1), vec2<i32>(0));
    let pos = uv * vec2<f32>(dims) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(pos));
    let w = fract(pos);
    if (w.x == 0.0 && w.y == 0.0) {
        return textureLoad(color_page, clamp(base, vec2<i32>(0), max_coord), 0);
    }
    let t00 = textureLoad(color_page, clamp(base, vec2<i32>(0), max_coord), 0);
    let t10 = textureLoad(color_page, clamp(base + vec2<i32>(1, 0), vec2<i32>(0), max_coord), 0);
    let t01 = textureLoad(color_page, clamp(base + vec2<i32>(0, 1), vec2<i32>(0), max_coord), 0);
    let t11 = textureLoad(color_page, clamp(base + vec2<i32>(1, 1), vec2<i32>(0), max_coord), 0);
    let p00 = vec4<f32>(t00.rgb * t00.a, t00.a);
    let p10 = vec4<f32>(t10.rgb * t10.a, t10.a);
    let p01 = vec4<f32>(t01.rgb * t01.a, t01.a);
    let p11 = vec4<f32>(t11.rgb * t11.a, t11.a);
    let pm = mix(mix(p00, p10, w.x), mix(p01, p11, w.x), w.y);
    let rgb = select(
        vec3<f32>(0.0),
        clamp(pm.rgb / pm.a, vec3<f32>(0.0), vec3<f32>(1.0)),
        pm.a > 0.0,
    );
    return vec4<f32>(rgb, pm.a);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv_fwidth = fwidth(in.uv);
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id);
    let kind = in.page & 3u;
    let corrected = (in.page & 4u) == 0u;
    var color: vec4<f32>;
    if (kind == 0u) {
        var coverage = textureSampleLevel(mask_page, atlas_sampler, in.uv, 0.0).r;
        if (corrected) {
            coverage = glyph_coverage(coverage, in.color.rgb);
        }
        color = vec4<f32>(in.color.rgb, in.color.a * coverage);
    } else if (kind == 1u) {
        let texel = sampleColorGlyph(in.uv);
        color = vec4<f32>(texel.rgb, texel.a * in.color.a);
    } else if (kind == 3u) {
        let texel = textureSampleLevel(color_page, atlas_sampler, in.uv, 0.0);
        // The median is the signed distance in units of the whole range.
        let sd = max(min(texel.r, texel.g), min(max(texel.r, texel.g), texel.b)) - 0.5;
        let unit_texel = vec2<f32>(1.0) / vec2<f32>(textureDimensions(color_page));
        let screen_tex_size = vec2<f32>(1.0) / max(uv_fwidth, vec2<f32>(1e-6));
        // Screen pixels per field texel. The antialiasing ramp is kept at
        // least a pixel wide. The edge bias moves the 0.5 contour outward by
        // its own texels: it is added in `sd` units (a texel is
        // 1 / MSDF_PX_RANGE of the range) and scaled by the ramp, so the
        // contour moves by the same field distance whether or not the ramp's
        // floor widened it. Where the field has saturated (`sd` at -0.5,
        // farther out than its range encodes) the bias fades to nothing over
        // its own reach, so the slot's padding and a glyph's counters take no
        // tint.
        let texel_px = 0.5 * dot(unit_texel, screen_tex_size);
        let screen_px_range = max(MSDF_PX_RANGE * texel_px, 1.0);
        let bias_reach = in.edge_bias / MSDF_PX_RANGE;
        let bias = clamp(sd + 0.5, 0.0, bias_reach);
        var coverage = clamp((sd + bias) * screen_px_range + 0.5, 0.0, 1.0);
        if (corrected) {
            coverage = glyph_coverage(coverage, in.color.rgb);
        }
        color = vec4<f32>(in.color.rgb, in.color.a * coverage);
    } else {
        // A silhouette: the colour glyph's coverage in the instance colour.
        let texel = textureSampleLevel(color_page, atlas_sampler, in.uv, 0.0);
        color = vec4<f32>(in.color.rgb, in.color.a * texel.a);
    }

    color.a = color.a * clip_alpha;

    return color;
}
