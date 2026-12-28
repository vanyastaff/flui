// A path drawn as tiles (ADR-0512), after `include/path_coverage.wgsl` and the piece that says
// what fills it.
//
// Vertex slot 0 holds the 16-byte `TileVertex` corners of the path's tiles in
// tile space, the path's own space times a power of two. Vertex slot 1 holds
// the 40-byte `ResidentMeshDraw` stepped per instance: the transform from
// tile space to device pixels and what fills it, a straight colour or a place in
// a gradient.

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

@group(1) @binding(0)
var<uniform> clip: ClipShape;

struct VertexInput {
    @location(0) position: vec2<f32>,
    // Where the tile's pieces start in the sheet, which corner of the tile
    // this is and the fill rule; the tile's piece count in the low half and
    // the winding of its reach's corner in the high half.
    @location(4) pieces: vec2<u32>,
}

struct InstanceInput {
    @location(1) affine_xy: vec4<f32>,
    @location(2) affine_t: vec2<f32>,
    @location(3) color: vec4<f32>,
}

fn vertexStage(input: VertexInput, instance: InstanceInput) -> VertexOutput {
    var output: VertexOutput;

    let a = instance.affine_xy;
    let world = vec2<f32>(
        a.x * input.position.x + a.z * input.position.y + instance.affine_t.x,
        a.y * input.position.x + a.w * input.position.y + instance.affine_t.y,
    );

    let clip_x = ((world.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    output.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    fillVertex(&output, input.position, instance.color);
    output.world_pos = world;
    output.in_reach = pathCornerInReach(input.pieces);
    output.half_box = pathHalfBox(a, input.pieces);
    output.pieces = input.pieces;

    return output;
}

fn shadeFragment(input: VertexOutput) -> ShadedFragment {
    var shaded: ShadedFragment;
    shaded.color = fillColor(input);
    let clipped = clipAlpha(input.clip_position.xy, input.world_pos, clip);
    shaded.coverage = clipped * pathCoverage(input.in_reach, input.half_box, input.pieces);
    return shaded;
}

@vertex
fn vs_main(input: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(input, instance);
}
