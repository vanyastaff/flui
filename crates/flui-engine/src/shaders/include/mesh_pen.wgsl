// What draws a line mesh or an area mesh in one draw: where its points land, its colour, and how wide
// its lines are.
//
// Prepended with `include/clip_shape.wgsl`.
struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct MeshPen {
    transform: vec4<f32>,
    // Where the origin of the bounds lands, and that origin.
    placed: vec4<f32>,
    // Premultiplied.
    color: vec4<f32>,
    // Of lines, in device pixels. An area has none.
    half_width: f32,
    // The rest is of lines drawn by a pattern alone (`line_pattern.wgsl`). How long one is, in units of
    // the mesh; below zero where it goes against the line.
    every: f32,
    // What part of it is a dash; none where it is an arrow.
    dash: f32,
    // Device pixels in a unit of the mesh.
    scale: f32,
    clip: ClipShape,
}

@group(2) @binding(0)
var<uniform> pen: MeshPen;

// `point` in device pixels from the first texel of the pass.
fn place(point: vec2<f32>) -> vec2<f32> {
    let linear = mat2x2<f32>(pen.transform.xy, pen.transform.zw);
    return linear * (point - pen.placed.zw) + (pen.placed.xy - viewport.root_origin);
}
