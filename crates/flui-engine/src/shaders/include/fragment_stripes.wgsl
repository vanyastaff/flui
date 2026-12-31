// Fragment entry point of a glyph shader in a window whose display has stripes: a glyph that
// takes them has a coverage of its own for each channel, and any other writes one coverage
// three times, which blends as `include/fragment_glyph.wgsl` does (ADR-0528 §3).
//
// Requires `wgpu::Features::DUAL_SOURCE_BLENDING` and the `enable dual_source_blending;`
// that each assembly prepends; its pipelines blend `Src1, OneMinusSrc1`. The blend stage
// multiplies the colour by its alpha, as it does without stripes, so a target of whole numbers
// cuts a colour outside of its gamut before the coverage is taken and not after. The module
// this is appended to supplies `VertexOutput` and `glyphFragment`.

struct StripedInk {
    // The colour, and the glyph's part of the target's alpha.
    @location(0) @blend_src(0) color: vec4<f32>,
    // The part of the destination each channel replaces.
    @location(0) @blend_src(1) replaced: vec4<f32>,
}

@fragment
fn fs_main(in: VertexOutput) -> StripedInk {
    let glyph = glyphFragment(in);
    var color = glyph.color.rgb;
    var alpha: vec4<f32>;
    if ((glyph.page & GLYPH_STRIPES) != 0u && (glyph.page & (GLYPH_RGB | GLYPH_BGR)) != 0u) {
        // Left to right, and the middle again: the mask, for the target's alpha.
        let texel = textureSampleLevel(color_page, atlas_sampler, glyph.uv, 0.0);
        let stripes = select(texel.rgb, texel.bgr, (glyph.page & GLYPH_BGR) != 0u);
        alpha = glyph.color.a * glyph.clip_alpha * vec4<f32>(
            glyph_coverage(stripes.r, color.r),
            glyph_coverage(stripes.g, color.g),
            glyph_coverage(stripes.b, color.b),
            texel.g,
        );
    } else {
        let ink = glyphInColor(glyph);
        color = ink.rgb;
        alpha = vec4<f32>(ink.a);
    }
    return StripedInk(vec4<f32>(color, alpha.a), alpha);
}
