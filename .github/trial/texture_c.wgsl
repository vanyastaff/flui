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
    @location(7) original_image_uv: vec4<f32>, // source sub-rectangle clamp bounds in texture UV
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
    // The viewport's headroom, handed on so the fragment stage binds no uniform
    // buffer for it: a device may allow only two per stage.
    @location(6) @interpolate(flat) headroom: f32,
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
// property of the PIPELINE (the straight and premultiplied pipelines of
// `instanced_texture_pair`), not of any one quad. `TextureSourceAlpha` in
// `pipelines/textures.rs` chooses it and the blend state together; the default here is
// the straight-alpha pipeline, which passes no constants.
override premultiplied_source: bool = false;

// Viewport uniform (for screen-space to clip-space conversion)
struct Viewport {
    size: vec2<f32>,      // Viewport size in pixels
    root_origin: vec2<f32>,
    // The window's headroom over SDR white, `1` with no presentation blit
    // (`GpuReplay::output_headroom`), read by `image_sample`.
    headroom: f32,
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
    out.headroom = viewport.headroom;

    return out;
}

// Straight-alpha coverage must be premultiplied BEFORE filtering; multiplying
// the hardware-filtered RGB by its filtered alpha compounds edge attenuation.
fn load_filtered_premultiplied_texel_at(
    coord: vec2<i32>,
    size: vec2<i32>,
    first: vec2<i32>,
    last: vec2<i32>,
    level: i32,
    headroom: f32,
    map_lod: f32,
) -> vec4<f32> {
    let clamped = clamp(coord, first, last);
    let texel = textureLoad(texture_view, clamped, level);
    let uv = (vec2<f32>(clamped) + vec2<f32>(0.5)) / vec2<f32>(size);
    return filterSourceTexel(image_sample_lod(texel, uv, texture_sampler, headroom, map_lod));
}

// One level's taps around `uv`, each premultiplied and run through the image's
// colour filter before it is weighed: a `width` of 1 reads the nearest texel, 2
// interpolates bilinearly and 4 weighs the Mitchell-Netravali cubic
// (`cubic.wgsl`). A tap outside `first..=last` reads the nearest texel inside.
fn filter_level(
    uv: vec2<f32>,
    level: i32,
    width: i32,
    bounds: vec4<i32>,
    headroom: f32,
) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(texture_view, level));
    let position = uv * vec2<f32>(size) - select(vec2<f32>(0.5), vec2<f32>(0.0), width == 1);
    let cell = floor(position);
    let t = position - cell;
    var across = vec4<f32>(1.0, 0.0, 0.0, 0.0);
    var down = across;
    var map_lod = 0.0;
    if (width == 2) {
        across = vec4<f32>(1.0 - t.x, t.x, 0.0, 0.0);
        down = vec4<f32>(1.0 - t.y, t.y, 0.0, 0.0);
        map_lod = image_gain_map_lod(vec2<f32>(size));
    } else if (width == 4) {
        across = mitchell_weights(t.x, MITCHELL_B, MITCHELL_C);
        down = mitchell_weights(t.y, MITCHELL_B, MITCHELL_C);
    }
    let base = vec2<i32>(cell) - vec2<i32>(width / 4);
    var sum = vec4<f32>(0.0);
    for (var j = 0; j < width; j = j + 1) {
        var row = vec4<f32>(0.0);
        for (var i = 0; i < width; i = i + 1) {
            let tap = base + vec2<i32>(i, j);
            row = row + load_filtered_premultiplied_texel_at(tap, size, bounds.xy, bounds.zw, level, headroom, map_lod) * across[i];
        }
        sum = sum + row * down[j];
    }
    if (width == 4) {
        return clamp_premultiplied(sum);
    }
    return sum;
}

// Inclusive `[first.x, first.y, last.x, last.y]` texel bounds of `level` whose
// downsampled level-zero support lies completely within `[ix0, ix1)`.
fn mip_clamp_bounds(
    level: i32,
    size_0: vec2<i32>,
    size_l: vec2<i32>,
    ix0: vec2<i32>,
    ix1: vec2<i32>,
) -> vec4<i32> {
    if (level <= 0) {
        return vec4<i32>(ix0, max(ix1 - vec2<i32>(1), ix0));
    }
    let shift = vec2<u32>(u32(level));
    let round_up = vec2<i32>((1 << u32(level)) - 1);
    let safe_first = select(vec2<i32>(0), (ix0 + round_up) >> shift, ix0 > vec2<i32>(0));
    let safe_last = select(
        size_l - vec2<i32>(1),
        (ix1 * size_l) / size_0 - vec2<i32>(1),
        ix1 < size_0,
    );
    return vec4<i32>(safe_first, safe_last);
}

// A straight image at `uv`, premultiplied. Every read goes through the one call
// of `filter_level` below, so the shader holds the image's colour filter once
// and not once a tap: the WARP of Windows Server 2025 corrupts its heap
// compiling the shader that holds it fourteen times.
fn filter_straight(
    uv: vec2<f32>,
    uv_dx: vec2<f32>,
    uv_dy: vec2<f32>,
    bounds: vec4<f32>,
    width: i32,
    trilinear: bool,
    headroom: f32,
) -> vec4<f32> {
    let size_0 = vec2<i32>(textureDimensions(texture_view, 0));
    let f_size_0 = vec2<f32>(size_0);
    let max_coord_0 = max(size_0 - vec2<i32>(1), vec2<i32>(0));
    let ix0 = clamp(vec2<i32>(round(bounds.xy * f_size_0)), vec2<i32>(0), max_coord_0);
    let ix1 = clamp(max(vec2<i32>(round(bounds.zw * f_size_0)), ix0 + vec2<i32>(1)), vec2<i32>(1), size_0);

    var n_samples = 1;
    var l0 = 0;
    var mip_t = 0.0;
    var major_uv = vec2<f32>(0.0);
    if (trilinear) {
        let len_x = length(uv_dx * f_size_0);
        let len_y = length(uv_dy * f_size_0);
        let p_max = max(len_x, len_y);
        let p_min = max(min(len_x, len_y), 1e-6);
        let aniso = clamp(ceil(p_max / p_min - 0.05), 1.0, 4.0);
        n_samples = select(1, i32(aniso), p_max > 1.0);
        let raw_lod = max(log2(max(p_max / f32(n_samples), 1.0)), 0.0);

        let num_levels = i32(textureNumLevels(texture_view));
        let cap_level = min(i32(ceil(raw_lod)), num_levels - 1);
        var max_level = 0;
        for (var lvl = 1; lvl <= cap_level; lvl = lvl + 1) {
            let sz = vec2<i32>(textureDimensions(texture_view, lvl));
            let cb = mip_clamp_bounds(lvl, size_0, sz, ix0, ix1);
            let kept = vec2<f32>(cb.zw - cb.xy + vec2<i32>(1));
            let span = vec2<f32>(ix1 - ix0) * vec2<f32>(sz) / f_size_0;
            if (all(cb.xy <= cb.zw) && all(kept >= min(span * 0.75, vec2<f32>(2.0)))) {
                max_level = lvl;
            } else {
                break;
            }
        }
        let lod = clamp(raw_lod, 0.0, f32(max_level));
        l0 = i32(floor(lod));
        mip_t = lod - f32(l0);
        major_uv = select(uv_dy, uv_dx, len_x >= len_y);
    }
    let n_levels = select(1, 2, mip_t > 0.0);

    var sum = vec4<f32>(0.0);
    for (var l = 0; l < n_levels; l = l + 1) {
        let level = l0 + l;
        let level_size = vec2<i32>(textureDimensions(texture_view, level));
        let level_bounds = mip_clamp_bounds(level, size_0, level_size, ix0, ix1);
        let share = select(1.0 - mip_t, mip_t, l == 1);
        for (var s = 0; s < n_samples; s = s + 1) {
            let offset = (f32(s) + 0.5) / f32(n_samples) - 0.5;
            sum = sum + share * filter_level(uv + major_uv * offset, level, width, level_bounds, headroom);
        }
    }
    return sum / f32(n_samples);
}

// Bit 3 of a straight source's mode: `FilterQuality::High`, which reads the
// Mitchell cubic of level zero where the draw magnifies along both axes. The
// low three bits keep the mode of every other footprint (`2` or `3`).
const SOURCE_BICUBIC: u32 = 8u;
const SOURCE_MODE_MASK: u32 = 7u;

fn sampledImage(in: VertexOutput) -> vec4<f32> {
    // wgsl-uniformity: the derivatives are taken here, before the first
    // branch on the per-instance source mode, which is not uniform; Tint
    // refuses a derivative under it even where naga accepts one.
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let mode = in.source_mode & SOURCE_MODE_MASK;
    let texels = vec2<f32>(textureDimensions(texture_view, 0));
    let bicubic = (in.source_mode & SOURCE_BICUBIC) != 0u
        && magnifies_for_cubic(uv_dx * texels, uv_dy * texels);
    var tex_color: vec4<f32>;
    if (mode >= 2u) {
        // The cubic weighs 4x4 taps, a nearest read one, every other read 2x2.
        let width = select(select(2, 1, mode == 4u), 4, bicubic);
        let trilinear = mode == 3u && !bicubic;
        tex_color = filter_straight(in.uv, uv_dx, uv_dy, in.original_image_uv, width, trilinear, in.headroom);
    } else {
        // Preserve hardware sampling and LOD for premultiplied and external image paths,
        // inset by half a texel along any cropped source boundary.
        let half_texel = vec2<f32>(0.5) / texels;
        let lo = select(
            vec2<f32>(0.0),
            in.original_image_uv.xy + half_texel,
            in.original_image_uv.xy > vec2<f32>(0.0),
        );
        let hi = select(
            vec2<f32>(1.0),
            in.original_image_uv.zw - half_texel,
            in.original_image_uv.zw < vec2<f32>(1.0),
        );
        let clamped_uv = clamp(in.uv, min(lo, hi), max(lo, hi));
        tex_color = textureSampleGrad(texture_view, texture_sampler, clamped_uv, uv_dx, uv_dy);
        if (mode == 1u) {
            tex_color.a = 1.0;
        }
    }

    tex_color = postFilterSampledImage(tex_color);

    // Apply tint (multiply)
    tex_color = tex_color * in.tint;

    return tex_color;
}

// The clip's coverage folded into a tinted source colour, shared by every
// fragment entry over this vertex stage.
//
// The clip lookup discards a fragment it excludes outright, and nothing here
// discards another: a transparent texel is a write, because a blend mode that
// replaces the destination (`Clear`, `Src`, `SrcIn`, ...) changes the pixels its
// source left transparent. A second `discard` on the lookup's answer would also be an
// internal error of FXC, which optimises a release build's shaders on Direct3D 12.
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

    return tex_color;
}

fn folded_image(in: VertexOutput) -> vec4<f32> {
    return fold_clip(sampledImage(in), in);
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(vertex, instance);
}
