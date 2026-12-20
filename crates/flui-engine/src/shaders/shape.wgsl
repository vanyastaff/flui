// Vertex shader for tessellated shape rendering
//
// Handles paths, polygons, strokes, and any tessellated geometry.
// Converts pixel coordinates to clip space using viewport uniform.

// Viewport uniform (for screen-space to clip-space conversion)
struct Viewport {
    size: vec2<f32>,      // Viewport size in pixels
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

// Per-batch SDF clip. Tessellated geometry has no instances to hang a clip
// slot on, so the clip is bound once per `TessellatedBatch` — the granularity
// the batcher already splits at, since it refuses to merge across a clip change.
struct ClipUniform {
    bounds: vec4<f32>,  // Clip-local [x, y, w, h]; device_to_local maps into it
    radii: vec4<f32>,   // Horizontal semi-axes [tl, tr, br, bl]
    radii_y: vec4<f32>, // Vertical semi-axes [tl, tr, br, bl]
    kind: vec4<u32>,    // [kind, folded mode, hard, _]: 0 = none, 1 = rrect, 2 = rsuperellipse, 3 = elliptical rrect; the folded mode is read by `foldedBlendMode`
    device_to_local: vec4<f32>, // [a, b, c, d], columns first
    local_origin: vec4<f32>,    // [tx, ty, 0, 0]
}

@group(1) @binding(0)
var<uniform> clip: ClipUniform;

struct VertexInput {
    @location(0) position: vec2<f32>,  // Position in pixel coordinates
    @location(1) color: vec4<f32>,     // RGBA color [0-1]
    @location(2) uv: vec2<f32>,        // UV coordinates (unused for now)
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    // Device-space position, carried for the clip SDF, which maps it
    // into clip-local space itself. `clip_position` is in
    // NDC by the time the fragment stage sees it, so it cannot serve here.
    @location(1) world_pos: vec2<f32>,
}

fn vertexStage(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;

    // Convert pixel coordinates to clip space [-1, 1] using viewport uniform
    let clip_x = ((input.position.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((input.position.y - viewport.root_origin.y) / viewport.size.y) * 2.0; // Flip Y for screen coords

    output.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    output.color = input.color;
    output.world_pos = input.position;

    return output;
}

// Fragment shading
//
// `include/coverage.wgsl` owns `ShadedFragment` and `premultipliedSource`, and
// `include/fragment_folded.wgsl` / `include/fragment_second_source.wgsl` own the
// two entry points. All this module owes them is `shadeFragment`.

fn shadeFragment(input: VertexOutput) -> ShadedFragment {
    let world_derivatives = screenDerivatives(input.world_pos);
    var shaded: ShadedFragment;
    shaded.color = input.color;
    // Tessellated geometry has no SDF of its own, so the clip is the only
    // source of partial coverage; see `clipAlpha` in `include/clip.wgsl`.
    shaded.coverage = clipAlpha(
        input.clip_position.xy,
        input.world_pos,
        world_derivatives,
        clip.bounds,
        clip.radii,
        clip.radii_y,
        // Bit 2 carries the clip layer's Clip mode; `clipAlpha` unpacks it.
        clip.kind.x | (clip.kind.z << 2u),
        clip.device_to_local,
        clip.local_origin,
    );
    return shaded;
}

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    return vertexStage(input);
}
