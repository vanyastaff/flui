// blur.wgsl
//
// Separable Gaussian blur (`fs_main`) and Dual Kawase pyramid blur
// (`fs_kawase_down`, `fs_kawase_up`) with full `TileMode` boundary addressing
// (`Decal`, `Clamp`, `Repeat`, `Mirror`). With a zero sigma `fs_main` reads
// its input once, bilinearly: into a target half the size along an axis it
// averages two texels (the halvings before a reduced Gaussian), and into a
// larger one it interpolates (the upsampling after it).
//
// Premultiplied-direct, sRGB-encoded (or linear float when bound to an
// `Rgba16Float` working target), matching Impeller's Gaussian contract.

struct BlurUniforms {
    // Source texture size in pixels (`src_texture` dimensions).
    texture_size: vec2<f32>,
    // Gaussian sigma for this sub-pass (`sigma_x` for H, `sigma_y` for V).
    sigma: f32,
    // Pass direction: 0.0 = horizontal (U axis), 1.0 = vertical (V axis).
    direction: f32,
    // Content rectangle in UV space `[min_u, min_v, max_u, max_v]`.
    content_rect_uv: vec4<f32>,
    // Dual Kawase per-axis tap step multiplier.
    kawase_offset: vec2<f32>,
    // Boundary addressing mode: 0 = Decal, 1 = Clamp, 2 = Repeat, 3 = Mirror.
    tile_mode: u32,
    // Texels the Gaussian pass reads on each side, from `kernel_radius` on the
    // CPU and at most `flui_painting::paint::MAX_BLUR_RADIUS`.
    radius: u32,
}

@group(0) @binding(0)
var<uniform> u: BlurUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

@group(0) @binding(2)
var src_sampler: sampler;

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

// Sample `src_texture` at `uv` honoring `u.tile_mode` over `u.content_rect_uv`.
fn sample_tiled(uv: vec2<f32>) -> vec4<f32> {
    if u.tile_mode == 0u {
        let inside: bool =
            uv.x >= u.content_rect_uv.x &&
            uv.y >= u.content_rect_uv.y &&
            uv.x <= u.content_rect_uv.z &&
            uv.y <= u.content_rect_uv.w;
        return select(
            vec4<f32>(0.0),
            textureSampleLevel(src_texture, src_sampler, uv, 0.0),
            inside,
        );
    }

    let half_texel: vec2<f32> = vec2<f32>(0.5) / u.texture_size;
    let center: vec2<f32> = 0.5 * (u.content_rect_uv.xy + u.content_rect_uv.zw);
    let lo: vec2<f32> = min(u.content_rect_uv.xy + half_texel, center);
    let hi: vec2<f32> = max(u.content_rect_uv.zw - half_texel, center);

    if u.tile_mode == 1u {
        return textureSampleLevel(src_texture, src_sampler, clamp(uv, lo, hi), 0.0);
    }

    let span: vec2<f32> = max(u.content_rect_uv.zw - u.content_rect_uv.xy, half_texel * 2.0);
    let t: vec2<f32> = (uv - u.content_rect_uv.xy) / span;
    if u.tile_mode == 2u {
        let wrapped: vec2<f32> = u.content_rect_uv.xy + (t - floor(t)) * span;
        return textureSampleLevel(src_texture, src_sampler, clamp(wrapped, lo, hi), 0.0);
    }

    let t_mod: vec2<f32> = t - 2.0 * floor(t * 0.5);
    let t_mir: vec2<f32> = vec2<f32>(1.0) - abs(t_mod - vec2<f32>(1.0));
    let mirrored: vec2<f32> = u.content_rect_uv.xy + t_mir * span;
    return textureSampleLevel(src_texture, src_sampler, clamp(mirrored, lo, hi), 0.0);
}

fn is_interior_uv(uv: vec2<f32>, lo: vec2<f32>, hi: vec2<f32>) -> bool {
    return uv.x >= lo.x && uv.y >= lo.y && uv.x <= hi.x && uv.y <= hi.y;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    if u.sigma <= 0.0 {
        return sample_tiled(in.uv);
    }

    let step_uv: vec2<f32> =
        select(vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), u.direction > 0.5) / u.texture_size;
    let r: i32 = i32(u.radius);
    let inv_2sigma2: f32 = -0.5 / (u.sigma * u.sigma);

    let half_texel: vec2<f32> = vec2<f32>(0.5) / u.texture_size;
    let center: vec2<f32> = 0.5 * (u.content_rect_uv.xy + u.content_rect_uv.zw);
    let pair_lo: vec2<f32> = select(
        min(u.content_rect_uv.xy + half_texel, center),
        u.content_rect_uv.xy,
        u.tile_mode == 0u,
    );
    let pair_hi: vec2<f32> = select(
        max(u.content_rect_uv.zw - half_texel, center),
        u.content_rect_uv.zw,
        u.tile_mode == 0u,
    );

    var acc: vec4<f32> = sample_tiled(in.uv);
    var tally: f32 = 1.0;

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
            if is_interior_uv(uv_p1, pair_lo, pair_hi) && is_interior_uv(uv_p2, pair_lo, pair_hi) {
                acc += textureSampleLevel(src_texture, src_sampler, in.uv + step_uv * offset, 0.0) * w_pair;
            } else {
                acc += sample_tiled(uv_p1) * w1 + sample_tiled(uv_p2) * w2;
            }

            let uv_n1: vec2<f32> = in.uv - step_uv * kf;
            let uv_n2: vec2<f32> = in.uv - step_uv * k2f;
            if is_interior_uv(uv_n1, pair_lo, pair_hi) && is_interior_uv(uv_n2, pair_lo, pair_hi) {
                acc += textureSampleLevel(src_texture, src_sampler, in.uv - step_uv * offset, 0.0) * w_pair;
            } else {
                acc += sample_tiled(uv_n1) * w1 + sample_tiled(uv_n2) * w2;
            }
            tally += 2.0 * w_pair;
            k += 2;
        } else {
            acc += sample_tiled(in.uv + step_uv * kf) * w1;
            acc += sample_tiled(in.uv - step_uv * kf) * w1;
            tally += 2.0 * w1;
            k += 1;
        }
    }

    if tally > 0.0 {
        return acc / tally;
    }
    return acc;
}

// 5-tap Dual Kawase downsample pass (2x reduction per level).
@fragment
fn fs_kawase_down(in: VertexOutput) -> @location(0) vec4<f32> {
    let step: vec2<f32> = (vec2<f32>(1.0) / u.texture_size) * u.kawase_offset;
    let c0: vec4<f32> = sample_tiled(in.uv) * 4.0;
    let c1: vec4<f32> = sample_tiled(in.uv + vec2<f32>(-step.x, -step.y));
    let c2: vec4<f32> = sample_tiled(in.uv + vec2<f32>( step.x, -step.y));
    let c3: vec4<f32> = sample_tiled(in.uv + vec2<f32>(-step.x,  step.y));
    let c4: vec4<f32> = sample_tiled(in.uv + vec2<f32>( step.x,  step.y));
    return (c0 + c1 + c2 + c3 + c4) * 0.125;
}

// 8-tap Dual Kawase tent upsample pass (2x expansion per level).
@fragment
fn fs_kawase_up(in: VertexOutput) -> @location(0) vec4<f32> {
    let half_px: vec2<f32> = (vec2<f32>(0.5) / u.texture_size) * u.kawase_offset;
    var acc: vec4<f32> = sample_tiled(in.uv + vec2<f32>(-2.0 * half_px.x, 0.0));
    acc += sample_tiled(in.uv + vec2<f32>(-half_px.x, half_px.y)) * 2.0;
    acc += sample_tiled(in.uv + vec2<f32>(0.0, 2.0 * half_px.y));
    acc += sample_tiled(in.uv + vec2<f32>(half_px.x, half_px.y)) * 2.0;
    acc += sample_tiled(in.uv + vec2<f32>(2.0 * half_px.x, 0.0));
    acc += sample_tiled(in.uv + vec2<f32>(half_px.x, -half_px.y)) * 2.0;
    acc += sample_tiled(in.uv + vec2<f32>(0.0, -2.0 * half_px.y));
    acc += sample_tiled(in.uv + vec2<f32>(-half_px.x, -half_px.y)) * 2.0;
    return acc * (1.0 / 12.0);
}
