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

// Instance input (per-gradient rectangle)
struct InstanceInput {
    @location(2) bounds: vec4<f32>,
    // Adjacent Rust fields share one attribute without changing their byte ABI:
    // linear parameter coefficients; radial center/radius/padding; sweep center/angles.
    @location(3) geometry: vec4<f32>,
    @location(4) corner_radii: vec4<f32>,
    @location(5) stops: vec2<u32>, // count, offset
    @location(6) clip_bounds: vec4<f32>,
    @location(7) clip_radii: vec4<f32>,
    @location(8) clip_kind: vec4<u32>,
    @location(9) clip_device_to_local: vec4<f32>,
    @location(10) clip_local_origin: vec4<f32>,
    @location(11) transform: vec4<f32>,
    @location(12) transform_translate: vec4<f32>,
}

// Vertex output / Fragment input
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,      // World space position
    @location(1) local_pos: vec2<f32>,      // Local position within bounds
    @location(2) @interpolate(flat) linear_parameter: vec4<f32>,
    @location(4) rect_size: vec2<f32>,
    @location(5) corner_radii: vec4<f32>,
    @location(6) @interpolate(flat) stop_count: u32,
    @location(7) @interpolate(flat) stop_offset: u32,
    @location(8) clip_bounds: vec4<f32>,
    @location(9) clip_radii: vec4<f32>,
    @location(10) @interpolate(flat) clip_kind: u32,
    @location(11) clip_device_to_local: vec4<f32>,
    @location(12) clip_local_origin: vec4<f32>,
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

    // Transform to world space
    let local_pos = vertex.position * instance.bounds.zw;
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
    out.stop_count = instance.stops.x;
    out.stop_offset = instance.stops.y;
    out.clip_bounds = instance.clip_bounds;
    out.clip_radii = instance.clip_radii;
    // Bit 2 carries the clip layer's Clip mode; `clipAlpha` unpacks it.
    out.clip_kind = instance.clip_kind.x | (instance.clip_kind.z << 2u);
    out.clip_device_to_local = instance.clip_device_to_local;
    out.clip_local_origin = instance.clip_local_origin;

    return out;
}

// =============================================================================
// Fragment shading
// =============================================================================
//
// `common/coverage.wgsl` owns `ShadedFragment` and `premultipliedSource`, and
// `common/fragment_folded.wgsl` / `common/fragment_second_source.wgsl` own the
// two entry points. All this module owes them is `shadeFragment`.

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    // Check if we're inside rounded corners (for clipping)
    let centered_pos = (in.local_pos / in.rect_size - 0.5) * in.rect_size;
    let dist = sdRoundedBox(centered_pos, in.rect_size * 0.5, in.corner_radii);

    // Local distance is not device distance under affine scaling. Evaluate
    // derivatives unconditionally; coverage, rather than a local-unit cutoff,
    // determines the edge contribution.

    // CPU-derived affine coefficients avoid distant-endpoint subtraction.
    let t = dot(in.local_pos, in.linear_parameter.xy) + in.linear_parameter.z;

    // Interpolate color from gradient stops
    var color = interpolateGradient(t, gradientStopCount(in.stop_count), in.stop_offset);

    // The gradient's own rounded-box edge and the clip's edge are both partial
    // coverage, and both belong on the coverage channel rather than folded into
    // the paint's alpha — see `common/coverage.wgsl`.
    // (`sdfToAlpha` takes derivatives, so it must be reached from uniform
    // control flow.)
    let edge_alpha = gradientEdgeCoverage(
        in.stop_count,
        sdfToAlpha(dist, centered_pos, sdRoundedBoxNormal(centered_pos, in.rect_size * 0.5, in.corner_radii)),
    );
    // Clip coverage — see `clipAlpha` in `common/clip.wgsl`.
    let clip_alpha = clipAlpha(
        in.clip_position.xy,
        in.world_pos,
        in.clip_bounds,
        in.clip_radii,
        in.clip_kind,
        in.clip_device_to_local,
        in.clip_local_origin,
    );

    var shaded: ShadedFragment;
    shaded.color = color;
    shaded.coverage = edge_alpha * clip_alpha;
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
