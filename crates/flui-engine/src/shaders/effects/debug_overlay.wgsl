// Post-composition debug overlay quads (ADR-0459 section 4): draws filled
// translucent tints (`border_px <= 0`) and hollow pixel outlines
// (`border_px > 0`) in one instanced pass over the presented target.
// Instance colours arrive already converted into the target's output encoding
// and premultiplied.

struct InstanceInput {
    // `(left, top, right, bottom)` in device pixels.
    @location(0) rect_px: vec4<f32>,
    // Premultiplied colour in the target's output encoding.
    @location(1) color: vec4<f32>,
    // `(border_px, inv_viewport_width, inv_viewport_height, 0)`.
    @location(2) params: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) rect_px: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) border_px: f32,
}

@vertex
fn vs_main(
    @builtin(vertex_index) vertex_index: u32,
    inst: InstanceInput,
) -> VertexOutput {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vertex_index];
    let px = mix(inst.rect_px.xy, inst.rect_px.zw, corner);
    let ndc = vec2<f32>(
        px.x * inst.params.y * 2.0 - 1.0,
        1.0 - px.y * inst.params.z * 2.0,
    );
    var output: VertexOutput;
    output.position = vec4<f32>(ndc, 0.0, 1.0);
    output.rect_px = inst.rect_px;
    output.color = inst.color;
    output.border_px = inst.params.x;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    if (input.border_px > 0.0) {
        let inner_min = input.rect_px.xy + vec2<f32>(input.border_px);
        let inner_max = input.rect_px.zw - vec2<f32>(input.border_px);
        let pos = input.position.xy;
        if (pos.x >= inner_min.x && pos.x < inner_max.x
            && pos.y >= inner_min.y && pos.y < inner_max.y) {
            discard;
        }
    }
    return input.color;
}
