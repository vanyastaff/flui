// Seeds a four-sample attachment from its target's single-sample image
// (ADR-0454 §3): every sample of a pixel takes the image's texel, so the
// pass's resolve writes the image back unchanged where nothing else draws.
//
// The image is a scratch copy of the target, the same size as the
// attachment, read texel for texel with `textureLoad` (no sampler, no
// filtering). The pass runs one fragment a pixel, at the pixel's centre.

@group(0) @binding(0)
var image: texture_2d<f32>;

// Fullscreen oversized triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(image, vec2<i32>(position.xy), 0);
}

// The draw a four-sample pass that drew nothing else ends with, so that no
// pass resolves without a draw (gfx-rs/wgpu#11415). Its three vertices are
// one point, so it rasterizes no fragment, and its pipeline masks every
// colour write.
@vertex
fn vs_empty() -> @builtin(position) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}

@fragment
fn fs_empty() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}
