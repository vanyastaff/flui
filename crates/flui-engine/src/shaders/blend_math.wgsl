// blend_math.wgsl
//
// Every blend formula the shaders apply, written once and keyed by one
// numbering of `flui_painting::paint::BlendMode`.
//
// ## Module composition (WESL)
//
// This file is a WESL module named by its path. Consumers import what they
// call, for example `import package::blend_math::blend_composite;`, and
// `build.rs` resolves the imports with the `wesl` compiler into plain WGSL
// under `OUT_DIR/shaders/`, which the pipelines include. Names are not
// mangled, so a consumer that defines one of these names again is a
// redefinition error when naga parses the composed shader.
//
// ## Mode numbers
//
// A mode's number is its declaration index in `BlendMode`, the enum
// `blend_state_for` matches; the uniform a pipeline fills carries
// `shaders::blend_mode_number(mode)`. The test beside that function reads
// every `BLEND_*` constant out of the shader text the crate embeds and holds
// it to the Rust number.
//
// ## Correctness contract
//
// The formulas are those of W3C Compositing and Blending Level 1 and match the
// CPU oracle `Color::blend` in `flui-painting/src/styling/color.rs`, whose
// private helpers (`hard_light`, `lum`, `clip_color`, `set_lum`, `sat`,
// `set_sat`) the leaf functions below port. Colors are byte values divided by
// 255, with no gamma linearisation, as the oracle computes them. The epsilon
// `1.1920929e-7` is `f32::EPSILON`, the value the oracle's `clip_color` uses.

// ── Mode numbers ─────────────────────────────────────────────────────────────

const BLEND_CLEAR: u32 = 0u;
const BLEND_SRC: u32 = 1u;
const BLEND_DST: u32 = 2u;
const BLEND_SRC_OVER: u32 = 3u;
const BLEND_DST_OVER: u32 = 4u;
const BLEND_SRC_IN: u32 = 5u;
const BLEND_DST_IN: u32 = 6u;
const BLEND_SRC_OUT: u32 = 7u;
const BLEND_DST_OUT: u32 = 8u;
const BLEND_SRC_ATOP: u32 = 9u;
const BLEND_DST_ATOP: u32 = 10u;
const BLEND_XOR: u32 = 11u;
const BLEND_PLUS: u32 = 12u;
const BLEND_MODULATE: u32 = 13u;
const BLEND_SCREEN: u32 = 14u;
const BLEND_OVERLAY: u32 = 15u;
const BLEND_DARKEN: u32 = 16u;
const BLEND_LIGHTEN: u32 = 17u;
const BLEND_COLOR_DODGE: u32 = 18u;
const BLEND_COLOR_BURN: u32 = 19u;
const BLEND_HARD_LIGHT: u32 = 20u;
const BLEND_SOFT_LIGHT: u32 = 21u;
const BLEND_DIFFERENCE: u32 = 22u;
const BLEND_EXCLUSION: u32 = 23u;
const BLEND_MULTIPLY: u32 = 24u;
const BLEND_HUE: u32 = 25u;
const BLEND_SATURATION: u32 = 26u;
const BLEND_COLOR: u32 = 27u;
const BLEND_LUMINOSITY: u32 = 28u;

// ── Any mode ─────────────────────────────────────────────────────────────────

/// `mode` applied to a premultiplied source `s` over a premultiplied
/// destination `d`, premultiplied out.
///
/// `clamp_plus` clamps the sum of `BLEND_PLUS` to 1.0, for a unit-range
/// target; without it alpha alone is clamped, for an extended-range target.
fn blend_composite(mode: u32, s: vec4<f32>, d: vec4<f32>, clamp_plus: bool) -> vec4<f32> {
    if mode <= BLEND_MODULATE {
        return blend_porter_duff(mode, s, d, clamp_plus);
    }
    return blend_advanced(mode, s, d);
}

// ── Porter-Duff modes (`BLEND_CLEAR` to `BLEND_MODULATE`) ────────────────────

/// The factors of a Porter-Duff mode from `BLEND_CLEAR` to `BLEND_XOR`:
/// `source * f.x + destination * f.y`. No source factor reads the source
/// alpha, and every destination factor is affine in it, which
/// `blend_porter_duff_covered` relies on. Plus and Modulate have no factor
/// form; any other number keeps the destination.
fn blend_porter_duff_factors(mode: u32, source_alpha: f32, destination_alpha: f32) -> vec2<f32> {
    switch mode {
        case BLEND_CLEAR: { return vec2<f32>(0.0, 0.0); }
        case BLEND_SRC: { return vec2<f32>(1.0, 0.0); }
        case BLEND_DST: { return vec2<f32>(0.0, 1.0); }
        case BLEND_SRC_OVER: { return vec2<f32>(1.0, 1.0 - source_alpha); }
        case BLEND_DST_OVER: { return vec2<f32>(1.0 - destination_alpha, 1.0); }
        case BLEND_SRC_IN: { return vec2<f32>(destination_alpha, 0.0); }
        case BLEND_DST_IN: { return vec2<f32>(0.0, source_alpha); }
        case BLEND_SRC_OUT: { return vec2<f32>(1.0 - destination_alpha, 0.0); }
        case BLEND_DST_OUT: { return vec2<f32>(0.0, 1.0 - source_alpha); }
        case BLEND_SRC_ATOP: { return vec2<f32>(destination_alpha, 1.0 - source_alpha); }
        case BLEND_DST_ATOP: { return vec2<f32>(1.0 - destination_alpha, source_alpha); }
        case BLEND_XOR: { return vec2<f32>(1.0 - destination_alpha, 1.0 - source_alpha); }
        default: { return vec2<f32>(0.0, 1.0); }
    }
}

/// A Porter-Duff mode over premultiplied colors; `clamp_plus` as in
/// `blend_composite`.
fn blend_porter_duff(mode: u32, s: vec4<f32>, d: vec4<f32>, clamp_plus: bool) -> vec4<f32> {
    if mode == BLEND_PLUS {
        if clamp_plus {
            return min(s + d, vec4<f32>(1.0));
        }
        return vec4<f32>(s.rgb + d.rgb, min(s.a + d.a, 1.0));
    }
    if mode == BLEND_MODULATE {
        return s * d;
    }
    let f = blend_porter_duff_factors(mode, s.a, d.a);
    return s * f.x + d * f.y;
}

/// `mix(d, blend_porter_duff(mode, s, d, clamp_plus), c)` for a source
/// `p = s * c` already weighted by its geometric coverage `c`.
///
/// It never divides by `c`, so a transparent paint keeps its coverage: the
/// destination factor is affine in source alpha, so
/// `c * factor(p.a / c) == c * factor(0) + p.a * (factor(1) - factor(0))`.
fn blend_porter_duff_covered(mode: u32, p: vec4<f32>, c: f32, d: vec4<f32>, clamp_plus: bool) -> vec4<f32> {
    if mode == BLEND_PLUS {
        if clamp_plus {
            return min(p + d * c, vec4<f32>(c)) + d * (1.0 - c);
        }
        return vec4<f32>(p.rgb + d.rgb, min(p.a + d.a * c, c) + d.a * (1.0 - c));
    }
    if mode == BLEND_MODULATE {
        return p * d + d * (1.0 - c);
    }
    let transparent = blend_porter_duff_factors(mode, 0.0, d.a);
    let opaque = blend_porter_duff_factors(mode, 1.0, d.a);
    return p * transparent.x
        + d * (1.0 - c + c * transparent.y + p.a * (opaque.y - transparent.y));
}

// ── Advanced modes (`BLEND_SCREEN` to `BLEND_LUMINOSITY`) ────────────────────

/// An advanced mode over premultiplied colors: the W3C source-over composite
/// of the blend function `B(cb, cs)` on straight colors, clamped to the unit
/// range.
///
/// `co = αs·(1-αb)·Cs + αs·αb·B(Cb, Cs) + (1-αs)·αb·Cb`, `αo = αs + αb·(1-αs)`.
fn blend_advanced(mode: u32, s: vec4<f32>, d: vec4<f32>) -> vec4<f32> {
    // Straight color is premultiplied over alpha, or 0 where alpha is 0.
    let cs = select(s.rgb / s.a, vec3<f32>(0.0), s.a <= 0.0);
    let cb = select(d.rgb / d.a, vec3<f32>(0.0), d.a <= 0.0);
    var blended: vec3<f32>;
    if mode >= BLEND_HUE {
        blended = blend_non_separable(mode, cb, cs);
    } else {
        blended = blend_separable(mode, cb, cs);
    }
    let rgb = s.a * (1.0 - d.a) * cs + s.a * d.a * blended + (1.0 - s.a) * d.a * cb;
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(s.a + d.a * (1.0 - s.a), 0.0, 1.0));
}

/// The separable blend function of `BLEND_SCREEN` to `BLEND_MULTIPLY` on
/// straight colors; any other number returns the source.
///
/// The channels go through one switch together. Direct3D's compiler writes out
/// every call, so a switch a channel would be three to read.
fn blend_separable(mode: u32, cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    switch mode {
        case BLEND_SCREEN: { return cb + cs - cb * cs; }
        // Overlay is HardLight with its arguments swapped.
        case BLEND_OVERLAY, BLEND_HARD_LIGHT: {
            let is_overlay = mode == BLEND_OVERLAY;
            return hard_light(select(cb, cs, is_overlay), select(cs, cb, is_overlay));
        }
        case BLEND_DARKEN: { return min(cb, cs); }
        case BLEND_LIGHTEN: { return max(cb, cs); }
        case BLEND_COLOR_DODGE: {
            let dodged = min(cb / max(1.0 - cs, SMALLEST_DIVISOR), vec3<f32>(1.0));
            return select(select(dodged, vec3<f32>(1.0), cs >= vec3<f32>(1.0)), vec3<f32>(0.0), cb <= vec3<f32>(0.0));
        }
        case BLEND_COLOR_BURN: {
            let burned = 1.0 - min((1.0 - cb) / max(cs, SMALLEST_DIVISOR), vec3<f32>(1.0));
            return select(select(burned, vec3<f32>(0.0), cs <= vec3<f32>(0.0)), vec3<f32>(1.0), cb >= vec3<f32>(1.0));
        }
        case BLEND_SOFT_LIGHT: {
            let darker = cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb);
            let curve = select(sqrt(max(cb, vec3<f32>(0.0))), ((16.0 * cb - 12.0) * cb + 4.0) * cb, cb <= vec3<f32>(0.25));
            let lighter = cb + (2.0 * cs - 1.0) * (curve - cb);
            return select(lighter, darker, cs <= vec3<f32>(0.5));
        }
        case BLEND_DIFFERENCE: { return abs(cb - cs); }
        case BLEND_EXCLUSION: { return cb + cs - 2.0 * cb * cs; }
        case BLEND_MULTIPLY: { return cb * cs; }
        default: { return cs; }
    }
}

/// The non-separable blend function of `BLEND_HUE` to `BLEND_LUMINOSITY` on
/// straight colors.
///
/// | mode | hue | saturation | luminosity |
/// |---|---|---|---|
/// | Hue | source | backdrop | backdrop |
/// | Saturation | backdrop | source | backdrop |
/// | Color | source | source | backdrop |
/// | Luminosity | backdrop | backdrop | source |
fn blend_non_separable(mode: u32, cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    let is_backdrops_hue = mode == BLEND_SATURATION || mode == BLEND_LUMINOSITY;
    var color = select(cs, cb, is_backdrops_hue);
    if mode != BLEND_COLOR && mode != BLEND_LUMINOSITY {
        color = set_sat(color, sat(select(cb, cs, is_backdrops_hue)));
    }
    return set_lum(color, lum(select(cb, cs, mode == BLEND_LUMINOSITY)));
}

// ── Leaf helpers (ports of `color.rs`) ───────────────────────────────────────

/// Below every channel, and every difference of one from 1.0, that an eight-bit color or a half
/// float holds and that is not zero. A quotient over less is past 1.0 and held to it either way.
const SMALLEST_DIVISOR: vec3<f32> = vec3<f32>(1.0e-30);

/// W3C `HardLight(cb, cs)`: multiply for a dark source, screen for a light one.
fn hard_light(cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    return select(1.0 - 2.0 * (1.0 - cb) * (1.0 - cs), 2.0 * cb * cs, cs <= vec3<f32>(0.5));
}

/// Luminosity of an RGB triple (W3C `Lum`).
fn lum(c: vec3<f32>) -> f32 {
    return 0.3 * c.r + 0.59 * c.g + 0.11 * c.b;
}

/// Clip an RGB triple back into `[0, 1]` while preserving luminosity (W3C
/// `ClipColor`). The epsilon guards avoid 0/0 when all channels are equal.
fn clip_color(c: vec3<f32>) -> vec3<f32> {
    let l = lum(c);
    let n = min(min(c.r, c.g), c.b);
    let x = max(max(c.r, c.g), c.b);
    var out = c;
    if n < 0.0 && abs(l - n) > 1.1920929e-7 {
        out = l + (out - l) * l / (l - n);
    }
    if x > 1.0 && abs(x - l) > 1.1920929e-7 {
        out = l + (out - l) * (1.0 - l) / (x - l);
    }
    return out;
}

/// Shift an RGB triple to the target luminosity (W3C `SetLum`).
fn set_lum(c: vec3<f32>, target_lum: f32) -> vec3<f32> {
    let d = target_lum - lum(c);
    return clip_color(c + d);
}

/// Saturation of an RGB triple (W3C `Sat`): max channel minus min channel.
fn sat(c: vec3<f32>) -> f32 {
    return max(max(c.r, c.g), c.b) - min(min(c.r, c.g), c.b);
}

/// Rescale an RGB triple to the target saturation (W3C `SetSat`): its least
/// channel becomes zero, its greatest `target_sat`, and the one between keeps
/// its place. A flat triple collapses to black.
fn set_sat(c: vec3<f32>, target_sat: f32) -> vec3<f32> {
    let least = min(min(c.r, c.g), c.b);
    let greatest = max(max(c.r, c.g), c.b);
    if greatest <= least { return vec3<f32>(0.0); }
    let scaled = (c - least) * target_sat / (greatest - least);
    return select(scaled, vec3<f32>(target_sat), c == vec3<f32>(greatest));
}
