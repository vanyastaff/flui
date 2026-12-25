// The coverage of a pixel beside a colour that is premultiplied already: what `coverage.wgsl`
// declares for a paint, for a shader that reads its colour off premultiplied texels. Dividing them
// by their alpha and multiplying them again would round them twice.

struct ShadedFragment {
    // Premultiplied.
    color: vec4<f32>,
    // The share of the pixel the clip and the shape leave.
    coverage: f32,
}

fn premultipliedSource(shaded: ShadedFragment) -> vec4<f32> {
    return shaded.color * shaded.coverage;
}
