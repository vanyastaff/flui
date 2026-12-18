// Sweep (Conic/Angular) Gradient Shader for FLUI
//
// Renders angular gradients around a center point; the stops and their
// interpolation are in `stops.wgsl`.
// Uses atan2 to compute the angle, then maps to color stops.
//
// Common use cases:
// - Color wheel / hue picker
// - Pie chart backgrounds
// - Circular progress indicators
// - Conic gradient decorations

// Vertex input (unit quad)
struct VertexInput {
    @location(0) position: vec2<f32>,
}

// Instance input (112 bytes per sweep gradient)
struct InstanceInput {
    @location(2) bounds: vec4<f32>,
    @location(3) geometry: vec4<f32>,
    @location(4) corner_radii: vec4<f32>,
    @location(5) stops_and_clip: vec4<u32>, // [stop_count, stop_offset, clip_id, flags]
    @location(6) transform: vec4<f32>,
    @location(7) transform_translate: vec4<f32>,
    @location(8) corner_radii_y: vec4<f32>,
}

// Vertex output
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) center: vec2<f32>,
    @location(2) angles: vec2<f32>,
    @location(3) rect_size: vec2<f32>,
    @location(4) @interpolate(flat) corner_radii: vec4<f32>,
    @location(5) @interpolate(flat) stop_count: u32,
    @location(6) @interpolate(flat) stop_offset: u32,
    @location(7) world_pos: vec2<f32>,
    @location(8) @interpolate(flat) clip_and_flags: vec2<u32>,
    @location(9) @interpolate(flat) corner_radii_y: vec4<f32>,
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
    out.angles = instance.geometry.zw;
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

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    // Evaluate derivatives in uniform control flow before the clip, the box's
    // field and the angle, tile and stop branches, each of which branches per
    // fragment.
    let centered_pos = in.local_pos - in.rect_size * 0.5;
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

    // Compute canonical angle in [0, 2*PI) clockwise from +X.
    let two_pi = 6.28318530718;
    let offset = in.local_pos - in.center;
    let raw_angle = atan2(offset.y, offset.x);
    var angle = select(raw_angle, raw_angle + two_pi, raw_angle < 0.0);

    // Map angle to signed parameter t over [start_angle, end_angle].
    // CPU packing normalizes start_angle into [0, 2*PI) while preserving
    // end_angle - start_angle. When the sweep stays within [0, 2*PI], angles
    // before start_angle yield t < 0 and angles past end_angle yield t > 1
    // (matching Skia and Impeller). When the sweep crosses the +X seam
    // (end_angle > 2*PI or end_angle < 0), unwrap across the seam so full
    // rotated turns and sectors straddling +X remain continuous.
    let start_angle = in.angles.x;
    let end_angle = in.angles.y;
    let angle_range = end_angle - start_angle;

    var t: f32;
    if (abs(angle_range) > 0.0001) {
        if (end_angle > two_pi) {
            let cut = select(
                0.5 * ((end_angle - two_pi) + start_angle),
                start_angle,
                angle_range >= two_pi,
            );
            if (angle < cut) {
                angle = angle + two_pi;
            }
        } else if (end_angle < 0.0) {
            let cut = select(
                0.5 * (start_angle + end_angle + two_pi),
                start_angle,
                -angle_range >= two_pi,
            );
            if (angle > cut) {
                angle = angle - two_pi;
            }
        }
        t = (angle - start_angle) / angle_range;
    } else {
        t = 0.0;
    }

    var valid: f32 = 1.0;
    let tile_mode = in.clip_and_flags.y & 3u;
    let color_space = (in.clip_and_flags.y >> 2u) & 3u;
    if (tile_mode == 1u) {
        t = t - floor(t);
    } else if (tile_mode == 2u) {
        let repeated = t - 2.0 * floor(t * 0.5);
        t = 1.0 - abs(repeated - 1.0);
    } else if (tile_mode == 3u && (t < 0.0 || t > 1.0)) {
        valid = 0.0;
    }
    t = clamp(t, 0.0, 1.0);

    // Interpolate color from gradient stops
    var color = interpolateGradientInSpace(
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
