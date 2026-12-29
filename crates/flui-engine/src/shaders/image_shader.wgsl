// Tiled and affine-transformed `Shader::Image` over a rounded quad, a mesh's
// triangles, the tiles of a path, or a textured mesh whose vertices name the point the image is
// sampled at and a colour the sample is combined with (ADR-0457 §2).
//
// The image has a texture of its own, so the sampler tiles it: it wraps, mirrors
// or clamps the texels it interpolates at every level (ADR-0501 §6).
//
// Prepended with `include/clip.wgsl` and what it reads, `cubic.wgsl`,
// `include/cubic_fetch.wgsl`, `include/tiled_read.wgsl`, `include/image_sample.wgsl`, whose range
// is bound at group 1, bindings 3 and 4, and `include/coverage_premultiplied.wgsl`, followed by
// the entry points of `include/fragment_folded.wgsl` and `include/fragment_isolated.wgsl`, and
// beside `image_shader_shape.wgsl` or `image_shader_tiles.wgsl`, which give the vertices and the
// coverage.
struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
    // The window's headroom over SDR white (`GpuReplay::output_headroom`). Its
    // size makes the block 32 bytes: WebGL2 and ANGLE bind a uniform block in
    // multiples of 16.
    @size(16) headroom: f32,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct ImageShaderUniforms {
    bounds: vec4<f32>,
    // The box's; of the tiles of a path, `[1 / units, x, y, 0]`: a point of tile space over the
    // tile units, from where its origin lies in the bounds; or of a textured mesh how its vertex
    // colour is combined (`blendVertexColor`).
    corner_radii: vec4<f32>,
    corner_radii_y: vec4<f32>,
    transform: vec4<f32>,
    transform_translate: vec4<f32>,
    // Inverse shader matrix mapping local `(x, y)` to image pixel `(img_x, img_y)`.
    inv_row0: vec4<f32>,
    inv_row1: vec4<f32>,
    // `[img_w, img_h, opacity, product]`, `product` of `blendVertexColor`.
    image_meta: vec4<f32>,
    // `[tile_x, tile_y, 0, bits]`: the `TILED_*` bits of `include/tiled_read.wgsl` and the `FLAG_*`
    // bits below.
    flags: vec4<u32>,
    // The shape that cuts the fill.
    clip: ClipShape,
}

// Beside the `TILED_*` bits. A textured mesh's vertex colours combine with the sample by the
// vertex blend mode.
const FLAG_VERTEX_COLORS: u32 = 2u;
// The image has a range, which its sample passes through.
const FLAG_RANGED: u32 = 16u;

@group(1) @binding(0)
var img_sampler: sampler;

@group(1) @binding(1)
var img_tex: texture_2d<f32>;

@group(2) @binding(0)
var<uniform> img_u: ImageShaderUniforms;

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

fn tiledImage() -> TiledImage {
    return TiledImage(img_u.flags.xy, img_u.flags.w);
}

// The share of the colour `readPoint` read at `uv` that lies inside a decal.
fn pointShare(uv: vec2<f32>, read: Footprint) -> f32 {
    let size = vec2<f32>(textureDimensions(img_tex, read.level));
    let share = decalShare(tiledImage(), uv * size, size);
    if (read.share == 0.0) {
        return share;
    }
    let next = vec2<f32>(textureDimensions(img_tex, read.level + 1));
    return mix(share, decalShare(tiledImage(), uv * next, next), read.share);
}

// The premultiplied `color` as the window shows the image's range, its gain map tiled as
// the image and averaged over the points that gave the colour, each by its share inside a
// decal.
fn rangedImage(color: vec4<f32>, read: Footprint, headroom: f32) -> vec4<f32> {
    let range = image_range();
    let weight = image_gain_weight(range, headroom);
    var map = vec4<f32>(0.0);
    if (weight > 0.0) {
        let size = vec2<f32>(textureDimensions(img_tex, 0)) * exp2(-(f32(read.level) + read.share));
        let lod = image_gain_map_lod(size);
        var shares = 0.0;
        for (var point = 0u; point < read.count; point = point + 1u) {
            let at = read.first + f32(point) * read.step;
            // Never zero: the cubic reaches further past an edge than this share does.
            let share = pointShare(at, read) + 1e-4;
            map = map + textureSampleLevel(image_gain_map, img_sampler, at, lod) * share;
            shares = shares + share;
        }
        map = map / shares;
    }
    return image_shown(range, color, map, weight, headroom);
}

// What a pixel of the fill is, at the fill's opacity.
fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let centered_pos = in.local_pos - img_u.bounds.zw * 0.5;
    let canvas_pt = sampledPoint(in) + img_u.bounds.xy;
    let img_px = vec2<f32>(
        img_u.inv_row0.x * canvas_pt.x + img_u.inv_row0.y * canvas_pt.y + img_u.inv_row0.z,
        img_u.inv_row1.x * canvas_pt.x + img_u.inv_row1.y * canvas_pt.y + img_u.inv_row1.z,
    );
    // wgsl-uniformity: the derivatives are taken before `clipAlpha`,
    // which branches on the fragment and may `discard`, before the box's field,
    // which branches per fragment, and before any branch below. They are of the
    // image's pixel before it is tiled, so a repeat's wrap is no step in them.
    let box_derivatives = screenDerivatives(centered_pos);
    let dpx_dx = dpdx(img_px);
    let dpx_dy = dpdy(img_px);
    let clip_alpha = clipAlpha(in.clip_position.xy, in.world_pos, img_u.clip);
    let coverage = clip_alpha * shapeCoverage(in, centered_pos, box_derivatives);

    let img_size = max(img_u.image_meta.xy, vec2<f32>(1.0));
    let uv = img_px / img_size;
    let image = tiledImage();
    let read = footprintOf(image, uv, dpx_dx, dpx_dy, img_size);
    var color: vec4<f32>;
    if ((image.bits & TILED_NEAREST) != 0u) {
        color = nearestTexel(img_tex, img_sampler, image, uv);
        if ((image.bits & TILED_STRAIGHT) != 0u) {
            color = vec4<f32>(color.rgb * color.a, color.a);
        }
    } else {
        color = filteredImage(img_tex, img_sampler, image, uv, read);
    }
    if ((image.bits & FLAG_RANGED) != 0u) {
        color = rangedImage(color, read, in.headroom);
    }
    color = withVertexColor(in, color);
    var shaded: ShadedFragment;
    shaded.color = color * img_u.image_meta.z;
    shaded.coverage = coverage;
    return shaded;
}
