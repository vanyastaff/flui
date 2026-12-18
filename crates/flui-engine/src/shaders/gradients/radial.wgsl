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
    @location(10) @interpolate(flat) tile: f32,
    @location(11) @interpolate(flat) corner_radii_y: vec4<f32>,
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
    out.tile = instance.geometry.w;
    out.rect_size = instance.bounds.zw;
    out.corner_radii = instance.corner_radii;
    out.corner_radii_y = instance.corner_radii_y;
    out.stop_count = instance.stops_and_clip.x;
    out.stop_offset = instance.stops_and_clip.y;
    out.world_pos = world_pos;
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

// A finite solution must also describe a circle with nonnegative radius.
fn admissibleRoot(t: f32, r0: f32, dr: f32) -> bool {
    let radius = r0 + t * dr;
    return abs(t) <= 3.402823e38 && radius >= 0.0 && radius <= 3.402823e38;
}

// The second component is coverage: points outside the cone have no solution.
fn radialParameter(p: vec2<f32>, center: vec2<f32>, radius: f32, focal: vec4<f32>) -> vec2<f32> {
    let d = center - focal.xy;
    let dr = radius - focal.z;
    let q = p * focal.w - focal.xy;
    if (all(d == vec2<f32>(0.0)) && radius == 0.0 && focal.z == 0.0) {
        return vec2<f32>(0.0, 1.0);
    }
    let a = dot(d, d) - dr * dr;
    let b = -2.0 * (dot(q, d) + focal.z * dr);
    let c = dot(q, q) - focal.z * focal.z;
    if (a == 0.0) {
        if (b == 0.0) { return vec2<f32>(0.0); }
        let t = -c / b;
        return vec2<f32>(t, select(0.0, 1.0, admissibleRoot(t, focal.z, dr)));
    }
    let discriminant = b * b - 4.0 * a * c;
    if (discriminant < 0.0) { return vec2<f32>(0.0); }
    if (discriminant == 0.0) {
        let t = -b / (2.0 * a);
        return vec2<f32>(t, select(0.0, 1.0, admissibleRoot(t, focal.z, dr)));
    }
    // Avoid cancellation in one root; the other follows from their product.
    let root = sqrt(discriminant);
    let stable = -0.5 * (b + select(-root, root, b >= 0.0));
    let t0 = stable / a;
    let t1 = c / stable;
    let valid0 = admissibleRoot(t0, focal.z, dr);
    let valid1 = admissibleRoot(t1, focal.z, dr);
    if (valid0 && valid1) { return vec2<f32>(max(t0, t1), 1.0); }
    if (valid0) { return vec2<f32>(t0, 1.0); }
    if (valid1) { return vec2<f32>(t1, 1.0); }
    return vec2<f32>(0.0);
}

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
    );
    let edge_alpha = gradientEdgeCoverage(
        in.stop_count,
        ellipticalRoundedBoxCoverage(
            centered_pos,
            box_derivatives,
            in.rect_size * 0.5,
            in.corner_radii,
            in.corner_radii_y,
        ),
    );

    let parameter = radialParameter(in.local_pos, in.center, in.radius, in.focal);
    var t = parameter.x;
    var valid = parameter.y;
    if (in.tile == 1.0) {
        t = t - floor(t);
    } else if (in.tile == 2.0) {
        let repeated = t - 2.0 * floor(t * 0.5);
        t = 1.0 - abs(repeated - 1.0);
    } else if (in.tile == 3.0 && (t < 0.0 || t > 1.0)) {
        valid = 0.0;
    }
    let color_space = (in.clip_and_flags.y >> 2u) & 3u;
    // Invalid roots must not reach stop interpolation with a NaN parameter.
    let color = interpolateGradientInSpace(
        select(0.0, t, valid != 0.0),
        gradientStopCount(in.stop_count),
        in.stop_offset,
        color_space,
        in.clip_position.xy,
    );

    var shaded: ShadedFragment;
    shaded.color = color;
    shaded.coverage = edge_alpha * clip_alpha * valid;
    return shaded;
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(vertex, instance);
}
