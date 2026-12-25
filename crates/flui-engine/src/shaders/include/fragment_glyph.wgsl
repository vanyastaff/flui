// Fragment entry point of a glyph shader: every glyph in one coverage, blended by the alpha
// of its straight colour. The module this is appended to supplies `VertexOutput` and
// `glyphFragment`.
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return glyphInColor(glyphFragment(in));
}
