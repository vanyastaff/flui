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
// Sampling is bilinear. Under a uniform CTM a glyph is drawn 1:1 on integer
// device pixels, where bilinear and nearest agree texel for texel; under a
// rotated or anisotropic CTM the quad is resampled and bilinear is what
// keeps it from shimmering. The per-instance SDF clip is the
// same `clipAlpha` every other instanced primitive evaluates, prepended
// from `include/clip.wgsl`.

struct VertexInput {
    @location(0) position: vec2<f32>,  // Unit quad corner [0, 1]
}

struct InstanceInput {
    @location(2) dst_rect: vec4<f32>,             // [x, y, width, height] in device or canonical MSDF texels
    @location(3) atlas: vec4<f32>,                // [u, v, page (0 mask / 1 colour / 2 colour silhouette / 3 msdf), px_range]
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
    @location(5) @interpolate(flat) px_range: f32,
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
    if (page == 0u) {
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
    out.px_range = instance.atlas.w;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv_fwidth = fwidth(in.uv);
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id);
    var color: vec4<f32>;
    if (in.page == 0u) {
        let coverage = textureSampleLevel(mask_page, atlas_sampler, in.uv, 0.0).r;
        color = vec4<f32>(in.color.rgb, in.color.a * coverage);
    } else if (in.page == 1u) {
        let texel = textureSampleLevel(color_page, atlas_sampler, in.uv, 0.0);
        color = vec4<f32>(texel.rgb, texel.a * in.color.a);
    } else if (in.page == 3u) {
        let texel = textureSampleLevel(color_page, atlas_sampler, in.uv, 0.0);
        let sd = max(min(texel.r, texel.g), min(max(texel.r, texel.g), texel.b)) - 0.5;
        let unit_range = vec2<f32>(max(in.px_range, 1.0)) / vec2<f32>(textureDimensions(color_page));
        let screen_tex_size = vec2<f32>(1.0) / max(uv_fwidth, vec2<f32>(1e-6));
        let screen_px_range = max(0.5 * dot(unit_range, screen_tex_size), 1.0);
        let coverage = clamp(sd * screen_px_range + 0.5, 0.0, 1.0);
        color = vec4<f32>(in.color.rgb, in.color.a * coverage);
    } else {
        // A silhouette: the colour glyph's coverage in the instance colour.
        let texel = textureSampleLevel(color_page, atlas_sampler, in.uv, 0.0);
        color = vec4<f32>(in.color.rgb, in.color.a * texel.a);
    }

    color.a = color.a * clip_alpha;

    return color;
}
