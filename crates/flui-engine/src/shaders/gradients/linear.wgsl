// Linear Gradient Shader for FLUI
//
// Renders linear gradients; the stops and their interpolation are in `stops.wgsl`.
// Supports arbitrary start/end points for any gradient angle.
//
// Common use cases:
// - Button backgrounds (top-to-bottom highlight)
// - Card headers (diagonal branding gradients)
// - Progress bars (horizontal gradients)
// - Background overlays (fade effects)

// Vertex input (unit quad)
struct VertexInput {
    @location(0) position: vec2<f32>,  // [0-1, 0-1]
}

// Instance input (112 bytes per gradient rectangle)
struct InstanceInput {
    @location(2) bounds: vec4<f32>,
    @location(3) geometry: vec4<f32>,
    @location(4) corner_radii: vec4<f32>,
    @location(5) stops_and_clip: vec4<u32>, // [stop_count, stop_offset, clip_id, flags]
    @location(6) transform: vec4<f32>,
    @location(7) transform_translate: vec4<f32>,
    @location(8) corner_radii_y: vec4<f32>,
}

// Vertex output / Fragment input
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,      // World space position
    @location(1) local_pos: vec2<f32>,      // Local position within bounds
    @location(2) @interpolate(flat) linear_parameter: vec4<f32>,
    @location(4) rect_size: vec2<f32>,
    @location(5) @interpolate(flat) corner_radii: vec4<f32>,
    @location(6) @interpolate(flat) stop_count: u32,
    @location(7) @interpolate(flat) stop_offset: u32,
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
// SDF Functions (for rounded corners clipping)
// =============================================================================

// =============================================================================
// Vertex Shader
// =============================================================================

fn vertexStage(
    vertex: VertexInput,
    instance: InstanceInput,
) -> VertexOutput {
    var out: VertexOutput;

    // Expand the unit quad by a 1.5 device-pixel fringe so rotated or scaled
    // rounded-box edges keep their full anti-aliased feather; meshes keep their
    // exact vertex positions.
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

    // Convert to clip space
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    out.clip_position = vec4<f32>(clip_x, clip_y, instance.transform_translate.z, 1.0);
    out.world_pos = world_pos;
    out.local_pos = local_pos;
    out.linear_parameter = instance.geometry;
    out.rect_size = instance.bounds.zw;
    out.corner_radii = instance.corner_radii;
    out.corner_radii_y = instance.corner_radii_y;
    out.stop_count = instance.stops_and_clip.x;
    out.stop_offset = instance.stops_and_clip.y;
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
    // field and the tile and stop branches, each of which branches per fragment.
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

    // CPU-derived affine coefficients avoid distant-endpoint subtraction.
    var t = dot(in.local_pos, in.linear_parameter.xy) + in.linear_parameter.z;
    var valid = 1.0;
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

// =============================================================================
// Usage Example (Rust side)
// =============================================================================
//
// A gradient reaches this shader as a `Shader` on a fill `Paint`:
// `Canvas::draw_rect(rect, &Paint::fill(..).with_shader(Shader::linear_gradient(..)))`.
// `batches/gradients.rs::dispatch_shader_rect` converts the shader's absolute
// `from`/`to` to rect-local pixels and records one `LinearGradientInstance`
// with the rounded rect's per-corner radii.

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(vertex, instance);
}
