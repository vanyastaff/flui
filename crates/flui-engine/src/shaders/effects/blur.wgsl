// blur.wgsl
//
// Separable Gaussian blur — one fragment shader parameterised by `direction`
// covers both the horizontal (U-axis) and vertical (V-axis) sub-passes.
//
// ## Correctness contracts
//
// **Premultiplied-direct, sRGB-encoded, NO unpremultiply.**
// The source texture is premultiplied RGBA in sRGB-encoded space (as rendered by
// the engine). Gaussian filtering in sRGB space with premultiplied values matches
// Impeller `gaussian_blur_filter_contents.cc:935` (`apply_unpremultiply=false`).
// This avoids the "dark halo" artefact that unpremultiply-first blur produces
// around translucent edges.
//
// **Exact √3-sigma kernel (Impeller match).**
// The kernel half-radius is `ceil(sigma × √3)`, matching Impeller's
// `kKernelRadiusPerSigma = √3` (`sigma.h:24`).  This is a deliberately tight
// kernel; running-sum renormalisation (below) compensates for the truncation.
//
// **Running-sum renormalisation.**
// Weights are accumulated into `tally` and the final `acc` is divided by `tally`
// rather than the theoretical integral. This exactly renormalises the truncated
// kernel: the result is correct even when the kernel is small relative to sigma.
//
// **Decal semantics.**
// wgpu has no `AddressMode::Decal`.  The H pass implements decal in-shader:
// samples outside `content_rect_uv` → `vec4(0.0)`.  The V pass decals at the
// texture edge `[0,1]` (reads the H-pass halo).
//
// **Anisotropic.**
// `sigma` is the sigma for *this* sub-pass: `sigma_x` for the H pass, `sigma_y`
// for the V pass.  The CPU driver (`apply_blur`) selects the sigma per direction.
//
// ## Bind-group layout (group 0)
//
// | Binding | Stage | Type                     | Content                          |
// |---------|-------|--------------------------|----------------------------------|
// | 0       | FS    | Uniform buffer           | `BlurUniforms` (32 bytes)        |
// | 1       | FS    | 2D float texture         | Source (premultiplied RGBA)      |
// | 2       | FS    | Linear-filtering sampler | Bilinear + ClampToEdge           |
//
// ## Vertex stage
//
// No vertex buffer. The VS synthesises 6 vertices from @builtin(vertex_index)
// covering the full viewport ([0,0]→[1,1] NDC quad, two CCW triangles).
// Mirrors morphology.wgsl exactly.
//
// ## Uniform layout (`BlurUniforms`, 32 bytes)
//
// | Byte offset | Size | Field            | Semantics                         |
// |-------------|------|------------------|-----------------------------------|
// | 0           | 8    | texture_size     | Source texture size in pixels     |
// | 8           | 4    | sigma            | Gaussian σ for this sub-pass      |
// | 12          | 4    | direction        | 0.0 = horizontal, 1.0 = vertical  |
// | 16          | 16   | content_rect_uv  | [min_u, min_v, max_u, max_v]      |
//
// Total = 32 bytes ✓

// ─── Uniforms ────────────────────────────────────────────────────────────────

// WGSL uniform-block layout (§13.4.1 / WebGPU §3.13.3):
//   vec2<f32>  →  8 bytes  (align 8)
//   f32        →  4 bytes  (align 4)
//   f32        →  4 bytes  (align 4)   — texture_size + sigma + direction = 16 bytes at offset 0
//   vec4<f32>  →  16 bytes (align 16)  — content_rect_uv at offset 16
// Total = 32 bytes ✓
struct BlurUniforms {
    /// Source texture size in pixels — used to convert kernel offsets to UV.
    texture_size: vec2<f32>,
    /// Gaussian sigma for this sub-pass (sigma_x for H, sigma_y for V).
    sigma: f32,
    /// Pass direction: 0.0 = horizontal (U axis), 1.0 = vertical (V axis).
    direction: f32,
    /// Content rectangle in UV space `[min_u, min_v, max_u, max_v]`.
    ///
    /// H pass: decal at the content rect — samples outside → `vec4(0.0)`.
    /// V pass: `[0.0, 0.0, 1.0, 1.0]` — decal at texture edge to include H halo.
    content_rect_uv: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> u: BlurUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

@group(0) @binding(2)
var src_sampler: sampler;

// ─── Vertex stage ─────────────────────────────────────────────────────────────

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0)       uv:       vec2<f32>,
}

// Full-viewport quad: 6 vertices from vertex_index, two CCW triangles.
// Covers NDC [(-1,-1)..(1,1)] with UV [(0,0)..(1,1)].
// Identical pattern to morphology.wgsl — no vertex buffer.
@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let xs = array<f32,6>(-1.0,  1.0, -1.0,  1.0,  1.0, -1.0);
    let ys = array<f32,6>(-1.0, -1.0,  1.0, -1.0,  1.0,  1.0);
    let us = array<f32,6>( 0.0,  1.0,  0.0,  1.0,  1.0,  0.0);
    let vs = array<f32,6>( 1.0,  1.0,  0.0,  1.0,  0.0,  0.0);

    var out: VertexOutput;
    out.position = vec4<f32>(xs[vi], ys[vi], 0.0, 1.0);
    out.uv       = vec2<f32>(us[vi], vs[vi]);
    return out;
}

// ─── Fragment stage ───────────────────────────────────────────────────────────

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Degenerate case: sigma <= 0 → identity (kernel_radius = 0, only centre tap).
    // `u` is the pass's uniform buffer, so this branch — and the
    // `textureSample` it guards — is in uniform control flow for WebGPU's
    // analysis. wgsl-uniformity: uniform
    if u.sigma <= 0.0 {
        let centre_uv: vec2<f32> = in.uv;
        let inside_centre: bool =
            centre_uv.x >= u.content_rect_uv.x &&
            centre_uv.y >= u.content_rect_uv.y &&
            centre_uv.x <= u.content_rect_uv.z &&
            centre_uv.y <= u.content_rect_uv.w;
        return select(
            vec4<f32>(0.0),
            textureSample(src_texture, src_sampler, centre_uv),
            inside_centre,
        );
    }

    // Direction step in UV for one pixel.
    let step_uv: vec2<f32> = select(vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), u.direction > 0.5) / u.texture_size;

    // Kernel half-radius in taps: ceil(sigma × √3).
    // √3 = 1.7320508 — Impeller's kKernelRadiusPerSigma (sigma.h:24).
    let r: i32 = i32(ceil(u.sigma * 1.7320508));
    let inv_2sigma2: f32 = -0.5 / (u.sigma * u.sigma);

    // Centre tap (i = 0, weight = 1.0).
    let inside_0: bool =
        in.uv.x >= u.content_rect_uv.x &&
        in.uv.y >= u.content_rect_uv.y &&
        in.uv.x <= u.content_rect_uv.z &&
        in.uv.y <= u.content_rect_uv.w;
    var acc: vec4<f32> = select(
        vec4<f32>(0.0),
        textureSampleLevel(src_texture, src_sampler, in.uv, 0.0),
        inside_0,
    );
    var tally: f32 = 1.0;

    // Symmetric hardware bilinear tap-pairing: each iteration handles two
    // adjacent offsets (k, k+1) on BOTH sides (+/-) using 1 bilinear fetch per
    // side whenever both texels lie inside `content_rect_uv`, halving both
    // texture fetches and `exp()` evaluations across the interior while keeping
    // exact decal guarding at `content_rect_uv` boundaries.
    var k: i32 = 1;
    loop {
        if k > r {
            break;
        }
        let kf: f32 = f32(k);
        let w1: f32 = exp(kf * kf * inv_2sigma2);
        if k + 1 <= r {
            let k2f: f32 = kf + 1.0;
            let w2: f32 = exp(k2f * k2f * inv_2sigma2);
            let w_pair: f32 = w1 + w2;
            let offset: f32 = (kf * w1 + k2f * w2) / w_pair;
            let uv_p1: vec2<f32> = in.uv + step_uv * kf;
            let uv_p2: vec2<f32> = in.uv + step_uv * k2f;
            let in_p1: bool =
                uv_p1.x >= u.content_rect_uv.x && uv_p1.y >= u.content_rect_uv.y &&
                uv_p1.x <= u.content_rect_uv.z && uv_p1.y <= u.content_rect_uv.w;
            let in_p2: bool =
                uv_p2.x >= u.content_rect_uv.x && uv_p2.y >= u.content_rect_uv.y &&
                uv_p2.x <= u.content_rect_uv.z && uv_p2.y <= u.content_rect_uv.w;
            if in_p1 && in_p2 {
                acc += textureSampleLevel(src_texture, src_sampler, in.uv + step_uv * offset, 0.0) * w_pair;
            } else {
                if in_p1 {
                    acc += textureSampleLevel(src_texture, src_sampler, uv_p1, 0.0) * w1;
                }
                if in_p2 {
                    acc += textureSampleLevel(src_texture, src_sampler, uv_p2, 0.0) * w2;
                }
            }

            let uv_n1: vec2<f32> = in.uv - step_uv * kf;
            let uv_n2: vec2<f32> = in.uv - step_uv * k2f;
            let in_n1: bool =
                uv_n1.x >= u.content_rect_uv.x && uv_n1.y >= u.content_rect_uv.y &&
                uv_n1.x <= u.content_rect_uv.z && uv_n1.y <= u.content_rect_uv.w;
            let in_n2: bool =
                uv_n2.x >= u.content_rect_uv.x && uv_n2.y >= u.content_rect_uv.y &&
                uv_n2.x <= u.content_rect_uv.z && uv_n2.y <= u.content_rect_uv.w;
            if in_n1 && in_n2 {
                acc += textureSampleLevel(src_texture, src_sampler, in.uv - step_uv * offset, 0.0) * w_pair;
            } else {
                if in_n1 {
                    acc += textureSampleLevel(src_texture, src_sampler, uv_n1, 0.0) * w1;
                }
                if in_n2 {
                    acc += textureSampleLevel(src_texture, src_sampler, uv_n2, 0.0) * w2;
                }
            }
            tally += 2.0 * w_pair;
            k += 2;
        } else {
            let uv_p: vec2<f32> = in.uv + step_uv * kf;
            if uv_p.x >= u.content_rect_uv.x && uv_p.y >= u.content_rect_uv.y &&
               uv_p.x <= u.content_rect_uv.z && uv_p.y <= u.content_rect_uv.w {
                acc += textureSampleLevel(src_texture, src_sampler, uv_p, 0.0) * w1;
            }
            let uv_n: vec2<f32> = in.uv - step_uv * kf;
            if uv_n.x >= u.content_rect_uv.x && uv_n.y >= u.content_rect_uv.y &&
               uv_n.x <= u.content_rect_uv.z && uv_n.y <= u.content_rect_uv.w {
                acc += textureSampleLevel(src_texture, src_sampler, uv_n, 0.0) * w1;
            }
            tally += 2.0 * w1;
            k += 1;
        }
    }

    // Renormalise: divide accumulated colour by sum of weights.
    // Guard against near-zero tally (only reachable at extreme sigma → r=0).
    if tally > 0.0 {
        return acc / tally;
    }
    return acc;
}
