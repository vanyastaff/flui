// Host wrapper for validated custom `FragmentProgram` shaders (ADR-0467).
// Prepended with `include/clip.wgsl` and what it reads, `include/coverage.wgsl`,
// `cubic.wgsl`, `include/cubic_fetch.wgsl`, `include/tiled_read.wgsl`, and
// `fragment_program_shape.wgsl`, `fragment_program_tiles.wgsl` or `fragment_program_vertices.wgsl`,
// followed by user `fn flui_fragment(frag_coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32>`,
// `include/fragment_folded.wgsl` and `include/fragment_isolated.wgsl`.

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

// An image a program reads, from a texture of its own. Rows of the affine map from a slot's `uv` to
// the image's, `[m00, m01, tx, 0]`.
struct FragmentProgramSlot {
    inv_row0: vec4<f32>,
    inv_row1: vec4<f32>,
    // `[tile_x, tile_y, bits, 0]`: `SLOT_BOUND` and the `TILED_*` bits of `include/tiled_read.wgsl`.
    slot_flags: vec4<u32>,
}

// Beside the `TILED_*` bits: the slot has an image.
const SLOT_BOUND: u32 = 2u;

struct FragmentProgramHost {
    bounds: vec4<f32>,
    // The corners of a box. Of the tiles of a path, `[1 / units, x, y, 0]`: a point of tile space
    // over the tile units, from where its origin lies in the bounds. Of a vertex mesh, how the
    // vertex colour is combined, with `product` (`blendVertexColor`).
    corner_radii: vec4<f32>,
    corner_radii_y: vec4<f32>,
    transform: vec4<f32>,
    transform_translate: vec4<f32>,
    // The box `uv` spans in a PaintQuad or a Mask, `[x, y, width, height]` in the space of
    // `local_pos`: `bounds` are fitted to the device grid, and it is not.
    uv_box: vec4<f32>,
    // Paint/Mask: `[opacity, product, 0, 0]`; Filter: `[reach_x, reach_y, 0, 0]`
    paint_meta: vec4<f32>,
    // `[0, user_vec4_count, use_mode, 0]`
    // use_mode: 0 = PaintQuad, 1 = PaintMesh, 2 = Filter, 3 = Mask
    flags: vec4<u32>,
    // The shape that cuts a Paint or a Mask.
    clip: ClipShape,
    slots: array<FragmentProgramSlot, 4>,
    // The first `flags.y` of them are the draw's.
    user_vec4s: array<vec4<f32>, 256>,
}

@group(2) @binding(0)
var<uniform> flui_host: FragmentProgramHost;

@group(1) @binding(1)
var flui_slot_tex_0: texture_2d<f32>;
@group(1) @binding(2)
var flui_slot_sampler_0: sampler;

@group(1) @binding(3)
var flui_slot_tex_1: texture_2d<f32>;
@group(1) @binding(4)
var flui_slot_sampler_1: sampler;

@group(1) @binding(5)
var flui_slot_tex_2: texture_2d<f32>;
@group(1) @binding(6)
var flui_slot_sampler_2: sampler;

@group(1) @binding(7)
var flui_slot_tex_3: texture_2d<f32>;
@group(1) @binding(8)
var flui_slot_sampler_3: sampler;

@group(1) @binding(9)
var flui_input_tex: texture_2d<f32>;
@group(1) @binding(10)
var flui_input_sampler: sampler;

// Current fragment's root device pixel position during `fs_filter`.
var<private> flui_input_pos: vec2<f32> = vec2<f32>(0.0, 0.0);

fn flui_uniform(index: u32) -> vec4<f32> {
    // The buffer holds the rows the draw has and those of other draws after them.
    if (index >= flui_host.flags.y) {
        return vec4<f32>(0.0);
    }
    return flui_host.user_vec4s[index];
}

// How far `uv` moves from this pixel to the next across and down, taken before the program runs:
// a program may read an image under a branch, where WGSL allows no derivative.
var<private> flui_uv_step_x: vec2<f32> = vec2<f32>(0.0, 0.0);
var<private> flui_uv_step_y: vec2<f32> = vec2<f32>(0.0, 0.0);

fn flui_uv_dx() -> vec2<f32> {
    return flui_uv_step_x;
}

fn flui_uv_dy() -> vec2<f32> {
    return flui_uv_step_y;
}

// The straight colour of `image` at `uv`, `ddx` and `ddy` the steps of it across and down.
fn slotColor(tex: texture_2d<f32>, samp: sampler, image: TiledImage, uv: vec2<f32>, ddx: vec2<f32>, ddy: vec2<f32>) -> vec4<f32> {
    if ((image.bits & TILED_NEAREST) != 0u) {
        return nearestTexel(tex, samp, image, uv);
    }
    let size = vec2<f32>(textureDimensions(tex, 0));
    let color = filteredImage(tex, samp, image, uv, footprintOf(image, uv, ddx * size, ddy * size, size));
    if (color.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(color.rgb / color.a, color.a);
}

// A read whose coordinate moves by `ddx` and `ddy` from a pixel to the next across and down.
fn flui_image_grad(slot: u32, uv: vec2<f32>, ddx: vec2<f32>, ddy: vec2<f32>) -> vec4<f32> {
    if (slot >= 4u) {
        return vec4<f32>(0.0);
    }
    let held = flui_host.slots[slot];
    if ((held.slot_flags.z & SLOT_BOUND) == 0u) {
        return vec4<f32>(0.0);
    }
    let image = TiledImage(held.slot_flags.xy, held.slot_flags.z);
    let turn = mat2x2<f32>(held.inv_row0.x, held.inv_row1.x, held.inv_row0.y, held.inv_row1.y);
    let place = turn * uv + vec2<f32>(held.inv_row0.z, held.inv_row1.z);
    let across = turn * ddx;
    let down = turn * ddy;
    if (slot == 0u) {
        return slotColor(flui_slot_tex_0, flui_slot_sampler_0, image, place, across, down);
    }
    if (slot == 1u) {
        return slotColor(flui_slot_tex_1, flui_slot_sampler_1, image, place, across, down);
    }
    if (slot == 2u) {
        return slotColor(flui_slot_tex_2, flui_slot_sampler_2, image, place, across, down);
    }
    return slotColor(flui_slot_tex_3, flui_slot_sampler_3, image, place, across, down);
}

// A read at the fill's own `uv`, or at one a constant away from it.
fn flui_image(slot: u32, uv: vec2<f32>) -> vec4<f32> {
    return flui_image_grad(slot, uv, flui_uv_step_x, flui_uv_step_y);
}

fn flui_input_load(coord: vec2<i32>, c_min: vec2<i32>, c_max: vec2<i32>) -> vec4<f32> {
    if (coord.x < c_min.x || coord.x >= c_max.x || coord.y < c_min.y || coord.y >= c_max.y) {
        return vec4<f32>(0.0);
    }
    return textureLoad(flui_input_tex, coord, 0);
}

fn flui_input(offset: vec2<f32>) -> vec4<f32> {
    if (flui_host.flags.z != 2u) {
        return vec4<f32>(0.0);
    }
    let reach = flui_host.paint_meta.xy;
    let clamped = clamp(offset, -reach, reach);
    let sample_root = flui_input_pos + clamped;
    let input_origin = flui_host.corner_radii.xy;
    let sample_texel = sample_root - input_origin;
    let tex_dims = vec2<i32>(textureDimensions(flui_input_tex, 0));
    let c_min = clamp(vec2<i32>(floor(flui_host.corner_radii_y.xy)), vec2<i32>(0), tex_dims);
    let c_max = clamp(vec2<i32>(ceil(flui_host.corner_radii_y.zw)), vec2<i32>(0), tex_dims);
    let pos = sample_texel - vec2<f32>(0.5);
    let cell = floor(pos);
    let base = vec2<i32>(cell);
    let f = pos - cell;
    let t00 = flui_input_load(base, c_min, c_max);
    let t10 = flui_input_load(base + vec2<i32>(1, 0), c_min, c_max);
    let t01 = flui_input_load(base + vec2<i32>(0, 1), c_min, c_max);
    let t11 = flui_input_load(base + vec2<i32>(1, 1), c_min, c_max);
    let row0 = mix(t00, t10, f.x);
    let row1 = mix(t01, t11, f.x);
    let premul = mix(row0, row1, f.y);
    if (premul.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(premul.rgb / premul.a, premul.a);
}

// The straight colour a program answered, within the range of a `Color`: extended channels a
// half float holds, and an alpha of `0..=1`.
fn answeredColor(color: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(
        clamp(color.rgb, vec3<f32>(-65504.0), vec3<f32>(65504.0)),
        clamp(color.a, 0.0, 1.0),
    );
}

struct FilterVertexOutput {
    @builtin(position) clip_position: vec4<f32>,
}

fn buildHostVertexOutput(local_pos: vec2<f32>, uv: vec2<f32>) -> VertexOutput {
    let world_pos = mat2x2<f32>(flui_host.transform.xy, flui_host.transform.zw) * local_pos + flui_host.transform_translate.xy;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    var out: VertexOutput;
    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.world_pos = world_pos;
    out.local_pos = local_pos;
    out.uv = uv;
    return out;
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let ux = array<f32, 6>(0.0, 1.0, 0.0, 1.0, 1.0, 0.0);
    let uy = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    let unit = vec2<f32>(ux[vi], uy[vi]);
    let fringe_device = 1.5;
    let col0_len = max(length(flui_host.transform.xy), 1e-6);
    let col1_len = max(length(flui_host.transform.zw), 1e-6);
    let size_safe = max(flui_host.bounds.zw, vec2<f32>(1e-6));
    let expand = vec2<f32>(fringe_device / col0_len, fringe_device / col1_len) / size_safe;
    let local_pos = (unit * (1.0 + 2.0 * expand) - expand) * flui_host.bounds.zw;
    let uv = (local_pos - flui_host.uv_box.xy) / max(flui_host.uv_box.zw, vec2<f32>(1e-6));
    return buildHostVertexOutput(local_pos, uv);
}

@vertex
fn vs_filter(@builtin(vertex_index) vi: u32) -> FilterVertexOutput {
    let px = array<f32, 6>(-1.0, 1.0, -1.0, 1.0, 1.0, -1.0);
    let py = array<f32, 6>(-1.0, -1.0, 1.0, -1.0, 1.0, 1.0);
    var out: FilterVertexOutput;
    out.clip_position = vec4<f32>(px[vi], py[vi], 0.0, 1.0);
    return out;
}

@fragment
fn fs_filter(in: FilterVertexOutput) -> @location(0) vec4<f32> {
    let root_pos = flui_host.corner_radii.zw + in.clip_position.xy;
    flui_input_pos = root_pos;
    let content_min = flui_host.bounds.xy;
    let content_size = max(flui_host.bounds.zw, vec2<f32>(1e-6));
    let uv = (root_pos - content_min) / content_size;
    flui_uv_step_x = vec2<f32>(1.0 / content_size.x, 0.0);
    flui_uv_step_y = vec2<f32>(0.0, 1.0 / content_size.y);
    let frag_coord = mat2x2<f32>(flui_host.transform.xy, flui_host.transform.zw) * root_pos + flui_host.transform_translate.xy;
    // Reference `flui_input_sampler` in a select-guarded dead path so the
    // bind-group layout stays uniform without multiplying an `Inf`/`NaN`
    // texel of a dirty `Rgba16Float` pooled target by `0.0`.
    let _sampler_keep = select(
        vec4<f32>(0.0),
        textureSampleLevel(flui_input_tex, flui_input_sampler, vec2<f32>(0.0), 0.0),
        flui_host.flags.w == 0xFFFFFFFFu,
    );
    let user_color = answeredColor(flui_fragment(frag_coord, uv) + _sampler_keep);
    let content_max = content_min + flui_host.bounds.zw;
    let inside = root_pos.x >= content_min.x && root_pos.x < content_max.x
        && root_pos.y >= content_min.y && root_pos.y < content_max.y;
    if (!inside) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(user_color.rgb * user_color.a, user_color.a);
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let centered_pos = in.local_pos - flui_host.bounds.zw * 0.5;
    // The derivatives come before user code, which may branch, and `flui_fragment` runs
    // in uniform control flow, before `clipAlpha`'s discard and the box's field,
    // which branches per fragment, so user `dpdx`/`dpdy`/`fwidth` calls remain WebGPU/Tint
    // uniform.
    let box_derivatives = screenDerivatives(centered_pos);
    // Of `uv` before it is clamped, which would leave a pixel at the edge no step.
    flui_uv_step_x = dpdx(in.uv);
    flui_uv_step_y = dpdy(in.uv);
    let uv = programUv(in);
    var user_color = answeredColor(flui_fragment(in.world_pos, uv));
    user_color = withVertexColor(in, user_color);
    user_color.a = user_color.a * flui_host.paint_meta.x;

    let clip_alpha = clipAlpha(in.clip_position.xy, in.world_pos, flui_host.clip);
    let shape_alpha = shapeCoverage(in, centered_pos, box_derivatives);

    var shaded: ShadedFragment;
    shaded.color = user_color;
    shaded.coverage = shape_alpha * clip_alpha;
    return shaded;
}
