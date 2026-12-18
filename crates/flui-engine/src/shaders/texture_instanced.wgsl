// Textured affine quads. Consecutive compatible images may share a draw;
// texture, blend and scissor changes preserve recording order.

// Vertex input (shared unit quad: [0,0] to [1,1])
struct VertexInput {
    @location(0) position: vec2<f32>,  // Quad corner [0 to 1]
}

// Instance input (80 bytes per image quad)
struct InstanceInput {
    @location(2) origin_and_x: vec4<f32>, // [ox, oy, xx, xy] device quad
    @location(3) src_uv: vec4<f32>,        // [u_min, v_min, u_max, v_max] in 0-1 range
    @location(4) tint: vec4<f32>,          // [r, g, b, a] in 0-1 range
    @location(5) axis_y: vec2<f32>,        // [yx, yy] device quad
    @location(6) clip_and_mode: vec2<u32>, // [clip_id, source_mode]
    @location(7) original_image_uv: vec4<f32>, // full image in atlas, not crop
}

// Vertex output / Fragment input
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,            // Texture coordinates
    @location(1) @interpolate(flat) tint: vec4<f32>,          // Tint color
    @location(2) world_pos: vec2<f32>,     // Device-pixel position for the clip SDF
    @location(3) @interpolate(flat) clip_id: u32,
    @location(4) @interpolate(flat) source_mode: u32,
    @location(5) @interpolate(flat) original_image_uv: vec4<f32>,
}

// =============================================================================
// SDF helpers
// =============================================================================
//
// Inlined rather than imported: WGSL here has no include mechanism, and
// `rect_instanced.wgsl` sets the convention of carrying its own copy. Both
// must stay identical — a clip that rounds differently per primitive is worse
// than no clip at all, because the seam only shows where two primitives meet.

// Whether the sampled texel is PREMULTIPLIED.
//
// It changes what a clip's coverage has to scale. A straight-alpha texel keeps
// its colour and scales only alpha; a premultiplied one carries its alpha in
// every channel, so all four must scale together. Scaling only alpha on a
// premultiplied source leaves `rgb > a`, and the premultiplied blend (src
// factor `One`) then contributes the fringe's colour at FULL strength over a
// destination that was only partly uncovered — a bright halo along the clip
// edge, brightest exactly where the feather is doing its work.
//
// `bool`, not a scale factor: a texel is premultiplied or it is not, and a
// numeric override would make "half premultiplied" representable and silently
// meaningless. The host passes 1.0/0.0 and naga maps it (`Scalar::BOOL` in
// `map_value_to_literal`).
//
// A pipeline-overridable constant rather than an instance lane because it is a
// property of the PIPELINE (`instanced_texture` vs `instanced_texture_premul`
// and the premultiplied composites), not of any one quad. `TextureSourceAlpha` in
// `pipelines/textures.rs` chooses it and the blend state together; the default here is
// the straight-alpha pipeline, which passes no constants.
override premultiplied_source: bool = false;

// Whether the pipeline's blend replaces the destination under a transparent
// source (`Clear`, `Src`, `SrcIn`, `DstIn`, `SrcOut`, `DstAtop`, `Modulate`).
//
// A layer composited with such a mode changes every pixel of its region, the
// ones its content left transparent included, so a transparent texel is a
// write, not a skip: discarding it would keep the destination exactly where
// the mode asks to replace it. Only a fragment the clip excludes outright is
// discarded then. Every other pipeline discards transparent texels, which
// leaves the destination as the blend would.
override replaces_destination: bool = false;

// Viewport uniform (for screen-space to clip-space conversion)
struct Viewport {
    size: vec2<f32>,      // Viewport size in pixels
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

@group(1) @binding(0)
var texture_sampler: sampler;

@group(1) @binding(1)
var texture_view: texture_2d<f32>;

fn vertexStage(
    vertex: VertexInput,
    instance: InstanceInput,
) -> VertexOutput {
    var out: VertexOutput;

    let world_pos = instance.origin_and_x.xy
        + vertex.position.x * instance.origin_and_x.zw
        + vertex.position.y * instance.axis_y;

    // Convert to clip space [-1, 1]
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0; // Flip Y for screen coords

    out.position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);

    // Calculate UV coordinates from source UV and vertex position
    let u_min = instance.src_uv.x;
    let v_min = instance.src_uv.y;
    let u_max = instance.src_uv.z;
    let v_max = instance.src_uv.w;

    out.uv = vec2<f32>(
        mix(u_min, u_max, vertex.position.x),
        mix(v_min, v_max, vertex.position.y)
    );

    out.tint = instance.tint;

    // The clip is evaluated in device pixels, so hand the fragment the same
    // world position the vertex was placed at, before viewport projection.
    out.world_pos = world_pos;
    out.clip_id = instance.clip_and_mode.x;
    out.source_mode = instance.clip_and_mode.y;
    out.original_image_uv = instance.original_image_uv;

    return out;
}

// Straight-alpha coverage must be premultiplied BEFORE filtering; multiplying
// the hardware-filtered RGB by its filtered alpha compounds edge attenuation.
fn load_filtered_premultiplied_texel(coord: vec2<i32>, size: vec2<i32>, bounds: vec4<f32>) -> vec4<f32> {
    let first = vec2<i32>(round(bounds.xy * vec2<f32>(size)));
    let last = vec2<i32>(round(bounds.zw * vec2<f32>(size))) - vec2<i32>(1);
    let clamped = clamp(coord, first, last);
    let texel = textureLoad(texture_view, clamped, 0);
    return filterSourceTexel(texel);
}

fn filter_straight_coverage(uv: vec2<f32>, bounds: vec4<f32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(texture_view, 0));
    let position = uv * vec2<f32>(size) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(position));
    let weight = fract(position);
    let tl = load_filtered_premultiplied_texel(base, size, bounds);
    let tr = load_filtered_premultiplied_texel(base + vec2<i32>(1, 0), size, bounds);
    let bl = load_filtered_premultiplied_texel(base + vec2<i32>(0, 1), size, bounds);
    let br = load_filtered_premultiplied_texel(base + vec2<i32>(1, 1), size, bounds);
    return mix(mix(tl, tr, weight.x), mix(bl, br, weight.x), weight.y);
}

// Bit 3 of a straight source's mode: `FilterQuality::High`, which reads the
// Mitchell cubic of level zero where the draw magnifies along both axes. The
// low three bits keep the mode of every other footprint (`2` or `3`).
const SOURCE_BICUBIC: u32 = 8u;
const SOURCE_MODE_MASK: u32 = 7u;

// The largest texel footprint of a pixel that reads the cubic. A draw at one
// texel per pixel, whose derivatives round to either side of one, keeps the
// bilinear taps, which read a texel centre as that texel: the cubic weighs its
// neighbours by 1/18 there and would soften an unscaled image.
const BICUBIC_FOOTPRINT: f32 = 0.999;

// The 4x4 Mitchell-Netravali taps (`cubic.wgsl`) of level zero around `uv`.
// Each tap goes through `load_filtered_premultiplied_texel`, as the bilinear
// taps do: it clamps the tap to `bounds`, the image's texels in an atlas page
// or a tile, and runs the image's colour filter on it before it is weighed.
fn filter_bicubic_coverage(uv: vec2<f32>, bounds: vec4<f32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(texture_view, 0));
    let position = uv * vec2<f32>(size) - vec2<f32>(0.5);
    let cell = floor(position);
    let base = vec2<i32>(cell);
    let t = position - cell;
    let wx = mitchell_weights(t.x, MITCHELL_B, MITCHELL_C);
    let wy = mitchell_weights(t.y, MITCHELL_B, MITCHELL_C);
    var sum = vec4<f32>(0.0);
    for (var j = 0; j < 4; j = j + 1) {
        var row = vec4<f32>(0.0);
        for (var i = 0; i < 4; i = i + 1) {
            row = row + load_filtered_premultiplied_texel(base + vec2<i32>(i - 1, j - 1), size, bounds) * wx[i];
        }
        sum = sum + row * wy[j];
    }
    return clamp_premultiplied(sum);
}

// The larger singular value of the map from a pixel step to a texel step: the
// most texels one pixel covers in any direction. Below one the draw magnifies
// along both axes; a map stretched along one axis and compressed along the
// other is above one and reads the minifying path.
fn largest_footprint(uv_dx: vec2<f32>, uv_dy: vec2<f32>, texels: vec2<f32>) -> f32 {
    let dx = uv_dx * texels;
    let dy = uv_dy * texels;
    let xx = dot(dx, dx);
    let yy = dot(dy, dy);
    let xy = dot(dx, dy);
    let spread = sqrt((xx - yy) * (xx - yy) + 4.0 * xy * xy);
    return sqrt(max(0.5 * (xx + yy + spread), 0.0));
}

fn sampledImage(in: VertexOutput) -> vec4<f32> {
    // wgsl-uniformity: the derivatives are taken here, before the first
    // branch on the per-instance source mode, which is not uniform; Tint
    // refuses a derivative under it even where naga accepts one.
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let mode = in.source_mode & SOURCE_MODE_MASK;
    let texels = vec2<f32>(textureDimensions(texture_view, 0));
    let bicubic = (in.source_mode & SOURCE_BICUBIC) != 0u
        && largest_footprint(uv_dx, uv_dy, texels) < BICUBIC_FOOTPRINT;
    var tex_color: vec4<f32>;
    if (bicubic) {
        tex_color = filter_bicubic_coverage(in.uv, in.original_image_uv);
    } else if (mode == 2u) {
        tex_color = filter_straight_coverage(in.uv, in.original_image_uv);
    } else if (mode == 3u) {
        // A footprint of at most one texel reads level zero through the
        // premultiplied taps: the sampler interpolates straight texels, which
        // darkens an opaque texel beside a transparent one. A wider footprint
        // reads the chain, whose levels the generator averaged premultiplied.
        let footprint = max(length(uv_dx * texels), length(uv_dy * texels));
        if (footprint <= 1.0) {
            tex_color = filter_straight_coverage(in.uv, in.original_image_uv);
        } else {
            tex_color = filterSourceTexel(
                textureSampleGrad(texture_view, texture_sampler, in.uv, uv_dx, uv_dy),
            );
        }
    } else if (mode == 4u) {
        let size = vec2<i32>(textureDimensions(texture_view, 0));
        let texel = vec2<i32>(floor(in.uv * vec2<f32>(size)));
        tex_color = load_filtered_premultiplied_texel(texel, size, in.original_image_uv);
    } else {
        // Preserve hardware sampling and LOD for premultiplied and external image paths.
        tex_color = textureSampleGrad(texture_view, texture_sampler, in.uv, uv_dx, uv_dy);
        if (mode == 1u) {
            tex_color.a = 1.0;
        }
    }

    // Apply tint (multiply)
    tex_color = tex_color * in.tint;

    return tex_color;
}

// The clip's coverage folded into a tinted source colour, shared by every
// fragment entry over this vertex stage.
fn fold_clip(source: vec4<f32>, in: VertexOutput) -> vec4<f32> {
    var tex_color = source;

    let clip_alpha = clipAlphaFromTable(
        in.position.xy,
        in.world_pos,
        in.clip_id,
    );

    // Premultiplied sources scale every channel by the coverage; straight-alpha
    // ones scale alpha alone. See `premultiplied_source`.
    let rgb_scale = select(1.0, clip_alpha, premultiplied_source);
    tex_color = vec4<f32>(tex_color.rgb * rgb_scale, tex_color.a * clip_alpha);

    // Preserve low-alpha fades. Destination-replacing modes also write zero-
    // alpha sources, but must leave fully clipped-out pixels untouched.
    if (replaces_destination && clip_alpha <= 0.0) {
        discard;
    }

    return tex_color;
}

fn folded_image(in: VertexOutput) -> vec4<f32> {
    return fold_clip(sampledImage(in), in);
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(vertex, instance);
}
