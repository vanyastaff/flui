// Fragment entry point: the paint and its coverage apart, for a fill drawn over an attachment
// of its own that a composite blends onto the target (`replay::portable_coverage`).
//
// The module this is appended to supplies `VertexOutput`, `shadeFragment` and
// `premultipliedSource`.
struct IsolatedFill {
    @location(0) source: vec4<f32>,
    @location(1) coverage: vec4<f32>,
}

@fragment
fn fs_isolated(input: VertexOutput) -> IsolatedFill {
    let shaded = shadeFragment(input);
    var output: IsolatedFill;
    output.source = premultipliedSource(shaded);
    output.coverage = vec4<f32>(shaded.coverage);
    return output;
}
