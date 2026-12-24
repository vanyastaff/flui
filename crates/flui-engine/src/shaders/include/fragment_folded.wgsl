
// Fragment entry point: coverage folded into the source alpha.
//
// One output channel carries both quantities, so a blend mode's destination
// factor sees `alpha x coverage` where it should see `alpha`. That is exact
// only when the factor absorbs the difference (`One`, `1 - srcAlpha` or `1 - src`);
// `pipelines::variants::coverage_must_not_fold` is false for exactly those
// modes, and this entry point serves them.
//
// Destination-sensitive fractional coverage uses independent isolation planes
// when a second blend source is unavailable. Binary coverage can use this entry
// with exact fixed-function factors, where nothing but the covered pixels is drawn:
// a fill over whole pixels is scissored to them (`ShaderFill::under`). Fractional
// saturating Plus uses isolation on either device because clamping and geometric
// coverage do not commute.
//
// The module this is appended to supplies `VertexOutput` and `shadeFragment`; `ShadedFragment` and
// `premultipliedSource` are those of `include/coverage.wgsl` or its own.
@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return premultipliedSource(shadeFragment(input));
}

// As `fs_main`, of a source held to 1.0 before its coverage scales it: `Screen` over a target
// that holds more (`folded_entry_point`, `pipelines/variants.rs`).
@fragment
fn fs_screen(input: VertexOutput) -> @location(0) vec4<f32> {
    var shaded = shadeFragment(input);
    let coverage = shaded.coverage;
    shaded.coverage = 1.0;
    return min(premultipliedSource(shaded), vec4<f32>(1.0)) * coverage;
}
