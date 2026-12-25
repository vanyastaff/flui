// A gradient over a path, in the `VertexOutput` of the piece before. `drawn` is the instance's
// `ResidentMeshDraw::color`: the place of the origin of the space the vertices are in, in the
// box of the gradient, and the index of the gradient's header among the stops.

fn fillVertex(output: ptr<function, VertexOutput>, position: vec2<f32>, drawn: vec4<f32>) {
    let gradient = gradientHeader(u32(drawn.z));
    (*output).place = drawn.xy + position * gradient.scale;
    (*output).box_size = gradient.box_size;
    (*output).ramp = gradient.ramp;
    (*output).geometry = gradient.geometry;
    (*output).focal = gradient.focal;
}

fn fillColor(input: VertexOutput) -> vec4<f32> {
    let gradient =
        GradientHeader(1.0, input.box_size, input.ramp, input.geometry, input.focal);
    return gradientColorAt(gradient, input.place, input.clip_position.xy);
}
