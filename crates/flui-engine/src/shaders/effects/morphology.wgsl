// morphology.wgsl
//
// One pass of a morphological filter: dilate (max) or erode (min) of a few
// samples along one axis of a premultiplied RGBA offscreen.
//
// A whole kernel is several of these passes, each with a window as many times
// wider than the one before as it takes samples; `record::morph_plan` plans
// them.
//
// ## Correctness contracts
//
// **Premultiplied-direct, NO unpremultiply.**
// Morphology max/min operates directly on premultiplied RGBA channel values:
// the per-channel maximum or minimum of the premultiplied texels in the kernel
// window, as Impeller's `morphology_filter.frag` does.
//
// **Decal, not ClampToEdge.**
// wgpu has no `AddressMode::Decal`. A sample whose UV falls outside
// `u.content_rect_uv` is transparent black for both dilate and erode, so the
// filter never bleeds content past the content rectangle and erodes its edges
// against the transparency around them.
//
// **One shader, two ops.**
// `u.op == 0.0` is dilate (init `vec4(0)`, accumulate `max`).
// `u.op == 1.0` is erode (init `vec4(65504, 65504, 65504, 1)`, accumulate `min`).
//
// ## Bind-group layout (group 0)
//
// | Binding | Stage | Type                  | Content                          |
// |---------|-------|-----------------------|----------------------------------|
// | 0       | FS    | Uniform buffer        | `MorphUniforms` (48 bytes)       |
// | 1       | FS    | 2D float texture      | Source (premultiplied RGBA)      |
// | 2       | FS    | Non-filtering sampler | Nearest + ClampToEdge            |
//
// ## Vertex stage
//
// No vertex buffer. The VS synthesizes 3 vertices from `@builtin(vertex_index)`
// forming an oversized CCW triangle covering the full viewport.

// ─── Uniforms ────────────────────────────────────────────────────────────────

struct MorphUniforms {
    /// Source texture size in pixels: used to convert sample places to UV.
    texture_size: vec2<f32>,
    /// Pass direction: 0.0 = horizontal (U axis), 1.0 = vertical (V axis).
    direction: f32,
    /// Operation selector: 0.0 = dilate (max), 1.0 = erode (min).
    op: f32,
    /// Content rectangle in UV space `[min_u, min_v, max_u, max_v]`.
    ///
    /// Samples outside this rectangle are transparent black (decal semantics).
    content_rect_uv: vec4<f32>,
    /// Where the samples lie, in texels from the one written: the first, the
    /// step to the next, the last, and how many there are.
    samples: vec4<i32>,
}

@group(0) @binding(0)
var<uniform> u: MorphUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

@group(0) @binding(2)
var src_sampler: sampler;

// ─── Vertex stage ─────────────────────────────────────────────────────────────

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0)       uv:       vec2<f32>,
}

// Fullscreen oversized CCW triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    var out: VertexOutput;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

// ─── Fragment stage ───────────────────────────────────────────────────────────

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Texel step size in UV for one pixel in each axis.
    let texel_size: vec2<f32> = vec2<f32>(1.0) / u.texture_size;

    // Direction vector: (1, 0) for horizontal (U), (0, 1) for vertical (V).
    let dir: vec2<f32> = select(vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), u.direction > 0.5);

    // Initialise the accumulator to the neutral element for the operation:
    //   dilate (op = 0): neutral = vec4(0) for max.
    //   erode  (op = 1): neutral = vec4(65504, 65504, 65504, 1) so HDR Rgba16Float
    //                    channels above 1.0 are preserved under min while alpha stays in [0, 1].
    var acc: vec4<f32> = select(
        vec4<f32>(0.0),
        vec4<f32>(65504.0, 65504.0, 65504.0, 1.0),
        u.op > 0.5,
    );

    // The source has one mip level, so the samples below read it at explicit
    // LOD 0 and take no derivative: the loop needs no uniformity argument, and
    // `no_shader_evaluates_implicit_derivatives_inside_a_loop` keeps it so.
    for (var i: i32 = 0; i < u.samples.w; i++) {
        let place = min(u.samples.x + i * u.samples.y, u.samples.z);
        let sample_uv: vec2<f32> = in.uv + dir * f32(place) * texel_size;

        // Transparent black outside the decal rectangle, for both ops: it is
        // what makes erode shrink at the content's edge (`min(acc, 0) == 0`),
        // where a neutral texel there would leave the edge as it is.
        let inside: bool =
            sample_uv.x >= u.content_rect_uv.x &&
            sample_uv.y >= u.content_rect_uv.y &&
            sample_uv.x <= u.content_rect_uv.z &&
            sample_uv.y <= u.content_rect_uv.w;
        let texel: vec4<f32> = select(
            vec4<f32>(0.0),
            textureSampleLevel(src_texture, src_sampler, sample_uv, 0.0),
            inside,
        );

        // Accumulate: dilate = max, erode = min.
        acc = select(max(acc, texel), min(acc, texel), u.op > 0.5);
    }

    // Output is premultiplied RGBA.
    return acc;
}
