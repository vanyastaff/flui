// Coverage and paint alpha, and the one place that knows they are different.
//
// This file is not a standalone shader: it is prepended to every shader whose
// fragment stage ends in one of `include/fragment_folded.wgsl` or
// `include/fragment_second_source.wgsl` (see the assemblies in `shaders.rs`),
// because WGSL has no include directive and module-scope
// declarations are order-independent.
//
// `clipAlpha` reports how much of the pixel the clip admits, and an instanced
// primitive's own SDF reports how much of the pixel its geometry covers;
// `color.a` is how opaque the paint is. Handing the blender their product as
// one number is exact only for a blend mode whose destination factor absorbs
// `1 - coverage` — see `destination_alpha_scale_for` (`pipelines/variants.rs`) for which modes
// those are and what the others need instead.
//
// This file defines only the shared vocabulary — `ShadedFragment` and
// `premultipliedSource`. The `@fragment` entry points that consume it live in
// the two sibling files named above, one per blend path; each consuming module
// supplies its own `VertexOutput` and its own `shadeFragment`. Because an entry
// point is written once rather than per module, a tessellated shape and a
// gradient cannot disagree about either quantity.

/// Paint colour and total coverage for one fragment.
struct ShadedFragment {
    /// Straight (NOT premultiplied) paint colour; `.a` is the paint's own alpha.
    color: vec4<f32>,
    /// The fraction of this pixel the fragment covers, in [0, 1] — the clip's
    /// coverage times the primitive's own, where it has one.
    coverage: f32,
}

/// The first blend source: PREMULTIPLIED colour, scaled by coverage.
///
/// Premultiplied is the correct input form for fixed-function Porter-Duff
/// blending, which every consumer of this file selects per blend mode. The
/// default SrcOver case pairs this with
/// `BlendState::PREMULTIPLIED_ALPHA_BLENDING` (src factor One).
///
/// Scaling the whole premultiplied source by coverage is exactly
/// `coverage x (the full-coverage source term)` for every mode in
/// `blend_state_for`, because no mode's SOURCE factor reads source alpha —
/// they read `0`, `1`, `dstAlpha`, `1 - dstAlpha`, or `dst`. That is why only
/// the DESTINATION half of the blend needs correcting for partial coverage,
/// and why both entry points can emit the same first source.
fn premultipliedSource(shaded: ShadedFragment) -> vec4<f32> {
    let a = shaded.color.a * shaded.coverage;
    return vec4<f32>(shaded.color.rgb * a, a);
}

/// Bit 31 of a gradient instance's stop-count word: a tessellated mesh, not
/// the instance's rounded box, supplies the primitive's geometry. The mesh's
/// triangles are its coverage, so the box contributes no edge of its own.
const GRADIENT_MESH_BIT: u32 = 0x80000000u;

/// The first bit of a gradient instance's flags word that holds the number
/// of its mode, which the folded-modes entry point reads
/// (`GRADIENT_FOLDED_MODE_SHIFT`, `record/effects/gradient.rs`); the bits below
/// hold the tile mode and how the stops are encoded (`pack_gradient_flags`).
const GRADIENT_FOLDED_MODE_SHIFT: u32 = 8u;

/// The number of a gradient draw's mode, from its instance's flags word.
fn gradientFoldedMode(flags: u32) -> u32 {
    return (flags >> GRADIENT_FOLDED_MODE_SHIFT) & 31u;
}

/// The stop count a gradient instance's stop-count word carries.
fn gradientStopCount(word: u32) -> u32 {
    return word & ~GRADIENT_MESH_BIT;
}

/// The primitive's own edge coverage: the rounded box's for a quad, full for
/// a mesh. `derivatives` are `p`'s screen derivatives, taken in uniform
/// control flow (`ScreenDerivatives`) before the clip and this call.
fn gradientEdgeCoverage(
    word: u32,
    p: vec2<f32>,
    derivatives: ScreenDerivatives,
    half: vec2<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
) -> f32 {
    if ((word & GRADIENT_MESH_BIT) != 0u) {
        return 1.0;
    }
    return ellipticalRoundedBoxCoverage(p, derivatives, half, rx, ry);
}
