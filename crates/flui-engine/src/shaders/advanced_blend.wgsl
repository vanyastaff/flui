// Advanced blend-mode composite shader.
//
// Supports separable/non-separable and Porter-Duff composites. The finished
// premultiplied result is selected against the original destination by the
// independently prepared geometric clip coverage.
//
// ## Pipeline contract
//
// - VS: generates a unit quad over `op_bounds` (device-space pixels) and
//   converts to clip space using `viewport_size`.  No vertex buffer is bound;
//   vertices are synthesised from `@builtin(vertex_index)`.
// - FS group 0:
//     binding 0 — `BlendUniforms` uniform
//     binding 1 — foreground texture (premultiplied RGBA f32)
//     binding 2 — backdrop copy texture (premultiplied RGBA f32)
//     binding 3 — clamp sampler, nearest unless the foreground is resampled
// - FS group 1 uses the shared viewport/clip layout: binding 1 mask texture,
//   binding 2 clip consumer. Binding 0 is present in the layout but unused here.
//
// ## Gamma space
//
// No `pow(2.2)` linearisation anywhere.  The textures store byte-channel
// values divided by 255 (i.e. the same encoding `Color::blend` uses).
// Introducing gamma linearisation here would diverge from the CPU oracle.
//
// ## Premultiplied flow
//
// Both input textures arrive premultiplied.  The fragment shader
// un-premultiplies to straight Cs/Cb before calling the blend function,
// then re-composites according to the W3C formula, and outputs premultiplied
// RGBA.  The pipeline blend state is REPLACE (the shader owns the full
// composite); no GPU fixed-function blending occurs.

// ── Uniforms ─────────────────────────────────────────────────────────────────

import package::blend_math::{hard_light, lum, clip_color, set_lum, sat, set_sat};

override clamp_plus: bool = true;

struct BlendUniforms {
    // Device-space pixel rectangle for the foreground layer: [x, y, w, h].
    // offset 0, size 16.
    op_bounds:    vec4<f32>,
    // Viewport size in device pixels [w, h] for clip-space conversion.
    // offset 16, size 8.
    viewport_size: vec2<f32>,
    // Origin of the backdrop copy rect in device pixels [x, y].
    // offset 24, size 8.
    copy_origin:  vec2<f32>,
    // Extent of the backdrop copy rect in device pixels [w, h].
    // offset 32, size 8.
    copy_extent:  vec2<f32>,
    // Group opacity pre-applied into the source sample.
    // offset 40, size 4.
    opacity:      f32,
    // Alignment gap: tint_rgb (vec3<f32>) requires 16-byte alignment,
    // so bytes 44-47 are padding. offset 44, size 4.
    _pad0:        f32,
    // Per-channel tint RGB pre-applied into the source sample (matches
    // `flush_opacity_layer` tint folding: tint = (tint_rgb * opacity, opacity)).
    // offset 48, size 12.
    tint_rgb:     vec3<f32>,
    // Blend mode discriminant; see `mode_to_u32` in pipeline.rs.
    // offset 60, size 4.
    mode:         u32,
    // Foreground UV min corner [u_min, v_min] for the src-UV remap.
    // The unit-quad UV from the VS is remapped to mix(src_uv_min, src_uv_max, uv)
    // before sampling the foreground texture.  Pass [0,0] for a full-viewport
    // foreground (identity remap). offset 64, size 8.
    src_uv_min:   vec2<f32>,
    // Foreground UV max corner [u_max, v_max].
    // Pass [1,1] for a full-viewport foreground. offset 72, size 8.
    src_uv_max:   vec2<f32>,
    // Hard clip rectangle [x, y, w, h] in CLIP-LOCAL space; a zero width or
    // height means no clip. It is the bounds of a rotated or skewed layer,
    // whose quad is their bounding box. offset 80, size 16.
    clip_rect:    vec4<f32>,
    // Device-to-clip-local mapping, columns first: [a, b, c, d].
    // offset 96, size 16.
    clip_inv:     vec4<f32>,
    // Translation of the device-to-clip-local mapping. offset 112, size 8.
    clip_origin:  vec2<f32>,
    // Pads the block to a multiple of 16. offset 120, size 8.
    _pad1:        vec2<f32>,
}

@group(0) @binding(0)
var<uniform> blend: BlendUniforms;

@group(0) @binding(1)
var foreground_tex: texture_2d<f32>;

@group(0) @binding(2)
var backdrop_tex:   texture_2d<f32>;

@group(0) @binding(3)
var blend_sampler: sampler;

struct CompositeClipConsumer { origin_enabled: vec4<i32> };
@group(1) @binding(1) var composite_clip_mask: texture_2d<f32>;
@group(1) @binding(2) var<uniform> composite_clip_consumer: CompositeClipConsumer;

fn composite_coverage(position: vec2<f32>) -> f32 {
    if composite_clip_consumer.origin_enabled.z == 0 { return 1.0; }
    let texel = vec2<i32>(floor(position)) - composite_clip_consumer.origin_enabled.xy;
    let extent = vec2<i32>(textureDimensions(composite_clip_mask));
    if any(texel < vec2<i32>(0)) || any(texel >= extent) { return 0.0; }
    return textureLoad(composite_clip_mask, texel, 0).r;
}

fn porter_duff(mode: u32, s: vec4<f32>, d: vec4<f32>) -> vec4<f32> {
    switch mode {
        case 15u: { return vec4<f32>(0.0); }
        case 16u: { return s; }
        case 17u: { return d; }
        case 18u: { return s + d*(1.0-s.a); }
        case 19u: { return d + s*(1.0-d.a); }
        case 20u: { return s*d.a; }
        case 21u: { return d*s.a; }
        case 22u: { return s*(1.0-d.a); }
        case 23u: { return d*(1.0-s.a); }
        case 24u: { return s*d.a + d*(1.0-s.a); }
        case 25u: { return d*s.a + s*(1.0-d.a); }
        case 26u: { return s*(1.0-d.a) + d*(1.0-s.a); }
        case 27u: {
            if clamp_plus {
                return min(s + d, vec4<f32>(1.0));
            }
            return vec4<f32>(s.rgb + d.rgb, min(s.a + d.a, 1.0));
        }
        case 28u: { return s*d; }
        default: { return d; }
    }
}

// ── Vertex shader ─────────────────────────────────────────────────────────────
//
// Synthesises 6 vertices (2 triangles, CCW) from `vertex_index` 0-5 that form
// a quad covering `op_bounds` in device space, then converts to clip space.
// No vertex buffer is bound; this avoids a CPU upload per draw.

struct VsOutput {
    // In the vertex shader this holds clip-space position; the rasteriser
    // converts it so that in the fragment shader @builtin(position) delivers
    // `frag_coord` — fragment-centre device pixel coordinates (col+0.5, row+0.5).
    @builtin(position) frag_pos: vec4<f32>,
    // Foreground texture UV in [0,1] within `op_bounds`.
    @location(0)       src_uv:   vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOutput {
    // Unit-quad corners for the 2-triangle strip (CCW winding).
    // Indices map: 0→TL, 1→TR, 2→BL, 3→TR, 4→BR, 5→BL
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), // TL
        vec2<f32>(1.0, 0.0), // TR
        vec2<f32>(0.0, 1.0), // BL
        vec2<f32>(1.0, 0.0), // TR
        vec2<f32>(1.0, 1.0), // BR
        vec2<f32>(0.0, 1.0), // BL
    );
    let uv = corners[vi];

    let bx = blend.op_bounds.x;
    let by = blend.op_bounds.y;
    let bw = blend.op_bounds.z;
    let bh = blend.op_bounds.w;

    // Device pixel position.
    let px = bx + uv.x * bw;
    let py = by + uv.y * bh;

    // Clip space: x in [-1,1], y flipped (screen Y grows down, clip Y up).
    let clip_x = (px / blend.viewport_size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - (py / blend.viewport_size.y) * 2.0;

    // Remap the unit-quad UV [0,1] to the foreground texture sub-region
    // [src_uv_min, src_uv_max].  For a full-viewport foreground (layer path)
    // src_uv_min=[0,0] and src_uv_max=[1,1] so this is the identity.
    // For a layer rendered to a full-viewport offscreen but covering only a
    // sub-region, src_uv_min/max map the quad UV to the covered texel range.
    let remapped_src_uv = mix(blend.src_uv_min, blend.src_uv_max, uv);

    var out: VsOutput;
    out.frag_pos = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.src_uv   = remapped_src_uv;
    return out;
}

// ── Blend helpers ─────────────────────────────────────────────────────────────
//
// The 6 shared leaf helpers (hard_light, lum, clip_color, set_lum, sat,
// set_sat) are defined in `blend_math.wgsl` and imported at the top of this
// file; `build.rs` resolves the import with WESL into plain WGSL.

fn separable_blend(mode: u32, cb: f32, cs: f32) -> f32 {
    switch mode {
        // Multiply  (mode 0)
        case 0u: { return cb * cs; }
        // Screen    (mode 1)
        case 1u: { return cb + cs - cb * cs; }
        // Overlay   (mode 2): overlay(cb,cs) == hard_light(cs,cb)
        case 2u: { return hard_light(cs, cb); }
        // Darken    (mode 3)
        case 3u: { return min(cb, cs); }
        // Lighten   (mode 4)
        case 4u: { return max(cb, cs); }
        // ColorDodge (mode 5) — exact branch order from color.rs:1040-1047
        case 5u: {
            if cb <= 0.0 { return 0.0; }
            if cs >= 1.0 { return 1.0; }
            return min(cb / (1.0 - cs), 1.0);
        }
        // ColorBurn (mode 6) — exact branch order from color.rs:1049-1056
        case 6u: {
            if cb >= 1.0 { return 1.0; }
            if cs <= 0.0 { return 0.0; }
            return 1.0 - min((1.0 - cb) / cs, 1.0);
        }
        // HardLight (mode 7)
        case 7u: { return hard_light(cb, cs); }
        // SoftLight (mode 8) — verbatim from color.rs:1059-1069
        case 8u: {
            if cs <= 0.5 {
                return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb);
            }
            var d: f32;
            if cb <= 0.25 {
                d = ((16.0 * cb - 12.0) * cb + 4.0) * cb;
            } else {
                d = sqrt(cb);
            }
            return cb + (2.0 * cs - 1.0) * (d - cb);
        }
        // Difference (mode 9)
        case 9u: { return abs(cb - cs); }
        // Exclusion  (mode 10)
        case 10u: { return cb + cs - 2.0 * cb * cs; }
        default: { return cs; }
    }
}

// Non-separable blend for Hue/Saturation/Color/Luminosity modes.
// mode discriminants: 11=Hue, 12=Saturation, 13=Color, 14=Luminosity.
fn nonseparable_blend(mode: u32, cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    switch mode {
        // Hue: hue of source, sat+lum of backdrop
        case 11u: { return set_lum(set_sat(cs, sat(cb)), lum(cb)); }
        // Saturation: sat of source, hue+lum of backdrop
        case 12u: { return set_lum(set_sat(cb, sat(cs)), lum(cb)); }
        // Color: hue+sat of source, lum of backdrop
        case 13u: { return set_lum(cs, lum(cb)); }
        // Luminosity: lum of source, hue+sat of backdrop
        case 14u: { return set_lum(cb, lum(cs)); }
        default: { return cs; }
    }
}

// ── Fragment shader ───────────────────────────────────────────────────────────

@fragment
fn fs_main(in: VsOutput) -> @location(0) vec4<f32> {
    // ── Sample foreground (premultiplied) ──────────────────────────────────
    let fg_pm = textureSample(foreground_tex, blend_sampler, in.src_uv);

    // Apply opacity + tint into the premultiplied source, matching the
    // flush_opacity_layer folding: tint = (tint_rgb * opacity, opacity).
    // Per replay.rs:496-502: src_pm_adjusted = fg_pm * vec4(tint_rgb, 1) * opacity
    let fg_pm_adjusted = vec4<f32>(
        fg_pm.rgb * blend.tint_rgb * blend.opacity,
        fg_pm.a   * blend.opacity,
    );

    // ── Sample backdrop copy (premultiplied) ───────────────────────────────
    //
    // frag_pos.xy carries frag_coord: the fragment centre in device pixels,
    // i.e. (col+0.5, row+0.5).  The backdrop copy starts at copy_origin and
    // spans copy_extent pixels.  For surface column `col`:
    //   texel index in copy = col - copy_origin.x
    //   uv = ((col - copy_origin.x) + 0.5) / copy_extent.x
    //       = (frag_pos.x - copy_origin.x) / copy_extent.x
    //
    // No additional +0.5: frag_coord already carries the half-texel offset.
    let bd_uv = (in.frag_pos.xy - blend.copy_origin) / blend.copy_extent;
    let bd_pm = textureSample(backdrop_tex, blend_sampler, bd_uv);

    // ── Un-premultiply both to straight Cs / Cb ────────────────────────────
    let as_ = fg_pm_adjusted.a;   // source alpha
    let ab  = bd_pm.a;            // backdrop alpha

    // Guard against division by zero: straight = premul / alpha, or 0 if alpha=0.
    let cs = select(fg_pm_adjusted.rgb / as_, vec3<f32>(0.0), as_ <= 0.0);
    let cb = select(bd_pm.rgb / ab,          vec3<f32>(0.0), ab  <= 0.0);

    // ── Blend function B(Cb, Cs) ───────────────────────────────────────────
    var blended: vec3<f32>;
    let m = blend.mode;
    if m >= 11u && m <= 14u {
        // Non-separable: Hue/Saturation/Color/Luminosity
        blended = nonseparable_blend(m, cb, cs);
    } else {
        // Separable: applied per channel
        blended = vec3<f32>(
            separable_blend(m, cb.r, cs.r),
            separable_blend(m, cb.g, cs.g),
            separable_blend(m, cb.b, cs.b),
        );
    }

    // ── W3C composite (color.rs:934-942) ──────────────────────────────────
    //
    // co = αs·(1-αb)·Cs + αs·αb·B(Cb,Cs) + (1-αs)·αb·Cb  (premultiplied)
    // αo = αs + αb·(1-αs)
    let out_rgb_pm = as_ * (1.0 - ab) * cs
                   + as_ * ab         * blended
                   + (1.0 - as_) * ab * cb;
    let out_a = as_ + ab * (1.0 - as_);

    // ── Hard clip ──────────────────────────────────────────────────────────
    //
    // A fragment outside the clip rectangle is discarded, leaving the
    // destination as it was. Tested after both samples, so the samples stay
    // in uniform control flow.
    let local = vec2<f32>(
        blend.clip_inv.x * in.frag_pos.x + blend.clip_inv.z * in.frag_pos.y + blend.clip_origin.x,
        blend.clip_inv.y * in.frag_pos.x + blend.clip_inv.w * in.frag_pos.y + blend.clip_origin.y,
    );
    let clip_on = blend.clip_rect.z > 0.0 && blend.clip_rect.w > 0.0;
    let inside = all(local >= blend.clip_rect.xy)
        && all(local <= blend.clip_rect.xy + blend.clip_rect.zw);
    if composite_clip_consumer.origin_enabled.z == 0 && clip_on && !inside {
        discard;
    }

    // ── out_a <= 0 → transparent (color.rs:945) ───────────────────────────
    var result = vec4<f32>(clamp(out_rgb_pm, vec3<f32>(0.0), vec3<f32>(1.0)),
                          clamp(out_a, 0.0, 1.0));
    if m >= 15u { result = porter_duff(m, fg_pm_adjusted, bd_pm); }
    // Coverage selects between the untouched destination and the full blend.
    // Scaling source alpha alone does not implement Clear, Src or DstIn.
    return mix(bd_pm, result, composite_coverage(in.frag_pos.xy));
}
