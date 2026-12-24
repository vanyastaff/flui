// One colour for the whole of a path, in the `VertexOutput` of the piece before.

fn fillVertex(output: ptr<function, VertexOutput>, position: vec2<f32>, color: vec4<f32>) {
    (*output).color = color;
}

fn fillColor(input: VertexOutput) -> vec4<f32> {
    return input.color;
}
