// Two-circle radial gradients; the stops and their interpolation are in `stops.wgsl`.

// Vertex input (unit quad)
struct VertexInput {
    @location(0) position: vec2<f32>,
}

// Instance input (128 bytes per radial gradient)
struct InstanceInput {
    @location(2) bounds: vec4<f32>,
    @location(3) geometry: vec4<f32>,
    @location(4) corner_radii: vec4<f32>,
    @location(5) stops_and_clip: vec4<u32>, // [stop_count, stop_offset, clip_id, flags]
    @location(6) transform: vec4<f32>,
    @location(7) transform_translate: vec4<f32>,
    @location(8) focal: vec4<f32>,
    @location(9) corner_radii_y: vec4<f32>,
}

// Vertex output
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) @interpolate(flat) center: vec2<f32>,
    @location(2) @interpolate(flat) radius: f32,
    @location(3) rect_size: vec2<f32>,
    @location(4) @interpolate(flat) corner_radii: vec4<f32>,
    @location(5) @interpolate(flat) stop_count: u32,
    @location(6) @interpolate(flat) stop_offset: u32,
    @location(7) world_pos: vec2<f32>,
    @location(8) @interpolate(flat) clip_and_flags: vec2<u32>,
    @location(9) @interpolate(flat) focal: vec4<f32>,
    @location(10) @interpolate(flat) corner_radii_y: vec4<f32>,
    @location(11) clip_place: vec2<f32>,
}

// Uniforms
struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

// =============================================================================
// SDF Functions
// =============================================================================

// =============================================================================
// Vertex Shader
// =============================================================================

fn vertexStage(
    vertex: VertexInput,
    instance: InstanceInput,
) -> VertexOutput {
    var out: VertexOutput;

    let is_mesh = (instance.stops_and_clip.x & 0x80000000u) != 0u;
    let fringe_device = 1.5;
    let col0_len = max(length(instance.transform.xy), 1e-6);
    let col1_len = max(length(instance.transform.zw), 1e-6);
    let size_safe = max(instance.bounds.zw, vec2<f32>(1e-6));
    let expand = vec2<f32>(fringe_device / col0_len, fringe_device / col1_len) / size_safe;
    let quad_pos = select(vertex.position * (1.0 + 2.0 * expand) - expand, vertex.position, is_mesh);
    let local_pos = quad_pos * instance.bounds.zw;
    let local_absolute = local_pos + instance.bounds.xy;
    let world_pos = mat2x2<f32>(instance.transform.xy, instance.transform.zw) * local_absolute + instance.transform_translate.xy;

    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.local_pos = local_pos;
    out.center = instance.geometry.xy;
    out.radius = instance.geometry.z;
    out.focal = instance.focal;
    out.rect_size = instance.bounds.zw;
    out.corner_radii = instance.corner_radii;
    out.corner_radii_y = instance.corner_radii_y;
    out.stop_count = instance.stops_and_clip.x;
    out.stop_offset = instance.stops_and_clip.y;
    out.world_pos = world_pos;
    out.clip_place = placeInClip(instance.stops_and_clip.z, world_pos);
    out.clip_and_flags = instance.stops_and_clip.zw;

    return out;
}

// =============================================================================
// Fragment shading
// =============================================================================
//
// `include/coverage.wgsl` owns `ShadedFragment` and `premultipliedSource`, and
// `include/fragment_folded.wgsl` / `include/fragment_second_source.wgsl` own the
// two entry points. All this module owes them is `shadeFragment`.

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    // Check if inside rounded corners
    let centered_pos = in.local_pos - in.rect_size * 0.5;

    // Local distance is not device distance under affine scaling. Evaluate
    // derivatives unconditionally; coverage, rather than a local-unit cutoff,
    // determines the edge contribution.

    // The gradient's own rounded-box edge and the clip's edge are both partial
    // coverage, and both belong on the coverage channel rather than folded into
    // the paint's alpha — see `include/coverage.wgsl`. The box's derivatives
    // are taken before the clip and the box's field, which branch per fragment.
    let box_derivatives = screenDerivatives(centered_pos);
    let clip_alpha = clipAlphaFromTable(
        in.clip_position.xy,
        in.world_pos,
        in.clip_and_flags.x,
        in.clip_place,
    );
    let edge_alpha = gradientEdgeCoverage(
        in.stop_count,
        centered_pos,
        box_derivatives,
        in.rect_size * 0.5,
        in.corner_radii,
        in.corner_radii_y,
    );

    let along = radialParameter(in.local_pos, in.center, in.radius, in.focal);
    let flags = in.clip_and_flags.y;
    let parameter = tiledParameter(along.x, along.y, flags & 3u);
    let color = interpolateGradientInSpace(
        parameter.x,
        gradientStopCount(in.stop_count),
        in.stop_offset,
        gradientEncoding(flags),
        in.clip_position.xy,
    );

    var shaded: ShadedFragment;
    shaded.color = color;
    shaded.coverage = edge_alpha * clip_alpha * parameter.y;
    return shaded;
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(vertex, instance);
}
