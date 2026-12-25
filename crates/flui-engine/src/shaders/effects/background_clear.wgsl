// A partial frame's clear of its damage to the frame's background.
//
// One oversized triangle covers the attachment; the pass's scissor keeps it
// inside the damage. The pipeline writes with blending off, so the colour
// replaces what the retained image held, alpha included.

struct ClearColor {
    color: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> clear: ClearColor;

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return clear.color;
}
