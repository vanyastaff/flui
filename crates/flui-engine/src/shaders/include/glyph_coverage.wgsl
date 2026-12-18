// Skia's correcting table for glyph coverage (ADR-0471 §1), included by both
// glyph shaders: `CoverageTable` in `resources/glyph_coverage.rs` builds it as
// 256 coverage entries by 8 text-luminance rows of `R8Unorm`, and the glyph
// atlas binds it beside its pages.

@group(1) @binding(3)
var coverage_table: texture_2d<f32>;

// `coverage` corrected for text of straight-alpha colour `color` blended in
// sRGB encoding. The row is the Rec. 709 luma of the encoded colour, taken of
// the colour as recorded and clamped afterwards: a wide colour (ADR-0470) has
// channels outside 0..1, and clamping each first would pick another row. The
// row is that luma's top three bits as a byte, as Skia's `preBlend` takes it.
// Between two entries the coverage is interpolated: a distance field's ramp
// and a resampled mask lie between the bytes the table holds.
fn glyph_coverage(coverage: f32, color: vec3<f32>) -> f32 {
    let luma = clamp(dot(color, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    let row = i32(u32(round(luma * 255.0)) >> 5u);
    let position = clamp(coverage, 0.0, 1.0) * 255.0;
    let low = min(i32(floor(position)), 254);
    let below = textureLoad(coverage_table, vec2<i32>(low, row), 0).r;
    let above = textureLoad(coverage_table, vec2<i32>(low + 1, row), 0).r;
    return mix(below, above, position - f32(low));
}
