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

// Vertex input
struct VertexInput {
    /// A corner of a mesh, or the name of one of a box (`include/box_parts.wgsl`).
    @location(0) position: vec2<f32>,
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
    /// `stepsThrough` the map of the box.
    @location(1) @interpolate(flat) steps: vec4<f32>,
    /// How far a step of one device pixel to the right and one down move the parameter, then the
    /// parameter at the middle of the box.
    @location(2) @interpolate(flat) along: vec3<f32>,
    /// The width and height of the box, then its middle (`middleInPass`).
    @location(4) @interpolate(flat) size_and_middle: vec4<f32>,
    @location(5) @interpolate(flat) corner_radii: vec4<f32>,
    @location(6) @interpolate(flat) stop_count: u32,
    @location(7) @interpolate(flat) stop_offset: u32,
    @location(8) @interpolate(flat) clip_and_flags: vec2<u32>,
    @location(9) @interpolate(flat) corner_radii_y: vec4<f32>,
    @location(10) clip_place: vec2<f32>,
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

    let corner = gradientCorner(
        vertex.position,
        instance.stops_and_clip.x,
        instance.bounds.zw,
        instance.transform,
        instance.corner_radii,
        instance.corner_radii_y,
    );

    let local = corner.uv * instance.bounds.zw + instance.bounds.xy;
    let linear = mat2x2<f32>(instance.transform.xy, instance.transform.zw);
    let world_pos = linear * local + instance.transform_translate.xy;

    // Convert to clip space
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    out.clip_position = vec4<f32>(clip_x, clip_y, instance.transform_translate.z, 1.0);
    out.world_pos = world_pos;
    out.clip_place = placeInClip(instance.stops_and_clip.z, world_pos);
    out.steps = stepsThrough(instance.transform);
    let parameter = instance.geometry.xyz;
    out.along = vec3<f32>(
        dot(parameter.xy, out.steps.xy),
        dot(parameter.xy, out.steps.zw),
        linearParameter(0.5 * instance.bounds.zw, parameter),
    );
    let middle = middleInPass(
        instance.transform,
        instance.transform_translate.xy,
        instance.bounds,
        viewport.root_origin,
    );
    out.size_and_middle = vec4<f32>(instance.bounds.zw, middle);
    out.corner_radii = instance.corner_radii;
    out.corner_radii_y = instance.corner_radii_y;
    out.stop_count = corner.word;
    out.stop_offset = instance.stops_and_clip.y;
    out.clip_and_flags = instance.stops_and_clip.zw;

    return out;
}

// =============================================================================
// Fragment shading
// =============================================================================
//
// `include/coverage.wgsl` owns `ShadedFragment` and `premultipliedSource`, and
// `include/fragment_folded.wgsl` / `include/fragment_weighted.wgsl` own the
// two entry points. All this module owes them is `shadeFragment`.

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let half = 0.5 * in.size_and_middle.xy;
    let place = placeInBox(in.steps, in.size_and_middle.zw, in.clip_position.xy);
    let clip_alpha = clipAlphaFromTable(
        in.clip_position.xy,
        in.world_pos,
        in.clip_and_flags.x,
        in.clip_place,
    );
    let edge_alpha = gradientEdgeCoverage(
        in.stop_count,
        place.p,
        place.derivatives,
        half,
        in.corner_radii,
        in.corner_radii_y,
    );

    let flags = in.clip_and_flags.y;
    // From the pixel itself: the middle of the box, without an edge, needs no place in it.
    let t = dot(in.clip_position.xy - in.size_and_middle.zw, in.along.xy) + in.along.z;
    let parameter = tiledParameter(t, 1.0, flags & 3u);
    let color = interpolateGradientInSpace(
        parameter.x,
        gradientStopCount(in.stop_count),
        in.stop_offset,
        gradientEncoding(flags),
        in.world_pos,
    );

    var shaded: ShadedFragment;
    shaded.color = color;
    shaded.coverage = edge_alpha * clip_alpha * parameter.y;
    return shaded;
}

// =============================================================================
// Usage Example (Rust side)
// =============================================================================
//
// A gradient reaches this shader as a `Shader` on a fill `Paint`:
// `Canvas::draw_rect(rect, &Paint::fill(..).with_shader(Shader::linear_gradient(..)))`.
// `packed_geometry` (`record/batches/gradients/geometry.rs`) turns the shader's absolute
// `from`/`to` into the coefficients of the parameter from the corner of the rect, and
// `dispatch_shader` records one `LinearGradientInstance` with the per-corner radii.

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(vertex, instance);
}
