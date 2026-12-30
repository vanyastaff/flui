// The vertices of a program over a box, a path or a mask, and what its colour goes through:
// nothing. `fragment_program_vertices.wgsl` stands in its place for a vertex mesh.

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    // `stepsThrough` the map of the box.
    @location(2) @interpolate(flat) steps: vec4<f32>,
    // The middle of the box (`middleInPass`).
    @location(3) @interpolate(flat) middle: vec2<f32>,
}

fn shapeVertex(local_pos: vec2<f32>, uv: vec2<f32>) -> VertexOutput {
    let box = vec4<f32>(0.0, 0.0, flui_host.bounds.zw);
    var out = buildHostVertexOutput(local_pos, uv);
    out.steps = stepsThrough(flui_host.transform);
    out.middle =
        middleInPass(flui_host.transform, flui_host.transform_translate.xy, box, viewport.root_origin);
    return out;
}

@vertex
fn vs_mesh(@location(0) unit: vec2<f32>) -> VertexOutput {
    return shapeVertex(unit * flui_host.bounds.zw, clamp(unit, vec2<f32>(0.0), vec2<f32>(1.0)));
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let ux = array<f32, 6>(0.0, 1.0, 0.0, 1.0, 1.0, 0.0);
    let uy = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    let unit = vec2<f32>(ux[vi], uy[vi]);
    let fringe_device = 1.5;
    let col0_len = max(length(flui_host.transform.xy), 1e-18);
    let col1_len = max(length(flui_host.transform.zw), 1e-18);
    let size_safe = max(flui_host.bounds.zw, vec2<f32>(1e-6));
    let expand = vec2<f32>(fringe_device / col0_len, fringe_device / col1_len) / size_safe;
    let local_pos = (unit * (1.0 + 2.0 * expand) - expand) * flui_host.bounds.zw;
    let uv = (local_pos - flui_host.uv_box.xy) / max(flui_host.uv_box.zw, vec2<f32>(1e-6));
    return shapeVertex(local_pos, uv);
}

fn programUv(in: VertexOutput) -> vec2<f32> {
    return clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0));
}

fn withVertexColor(in: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    return color;
}

// Triangles are their own coverage.
fn shapeCoverage(in: VertexOutput) -> f32 {
    if (flui_host.flags.z != 0u) {
        return 1.0;
    }
    let half = flui_host.bounds.zw * 0.5;
    let place = placeInBox(in.steps, in.middle, in.clip_position.xy);
    return ellipticalRoundedBoxCoverage(
        place.p,
        place.derivatives,
        half,
        flui_host.corner_radii,
        flui_host.corner_radii_y,
    );
}
