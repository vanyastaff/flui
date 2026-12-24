// Skia's correcting table for glyph coverage (ADR-0471 §1), included by the
// glyph shaders: `CoverageTable` in `resources/glyph_coverage.rs` builds it as
// 256 coverage entries by 8 text-luminance rows of `R8Unorm`, and the glyph
// atlas binds it beside its pages.

@group(1) @binding(3)
var coverage_table: texture_2d<f32>;

// The Rec. 709 luma of an encoded colour as it was recorded: a wide one
// (ADR-0470) has channels outside 0..1, and clamping each first would pick
// another row of the table.
fn luma(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// `coverage` corrected for text blended in sRGB encoding, `light` being the
// luma of its straight-alpha colour, or the colour's own channel where the
// coverage is that channel's alone. The row is the top three bits of `light`
// as a byte, as Skia's `preBlend` takes it.
// Between two entries the coverage is interpolated: a distance field's ramp
// and a resampled mask lie between the bytes the table holds.
fn glyph_coverage(coverage: f32, light: f32) -> f32 {
    let row = i32(u32(round(clamp(light, 0.0, 1.0) * 255.0)) >> 5u);
    let position = clamp(coverage, 0.0, 1.0) * 255.0;
    let low = min(i32(floor(position)), 254);
    let below = textureLoad(coverage_table, vec2<i32>(low, row), 0).r;
    let above = textureLoad(coverage_table, vec2<i32>(low + 1, row), 0).r;
    return mix(below, above, position - f32(low));
}
