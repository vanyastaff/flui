// Presentation blit: a retained image onto the swap chain's texture, texel for
// texel from the top left corner, with no blend.
//
// It is the present path of a surface that does not support COPY_SRC and of one
// whose texture is larger than the frame: the frame is drawn into a retained
// image that supports it, of the frame's own size.
//
// Guarantees:
// - Each texel of the image is written as it is: the pixels of a direct render.
// - Past the image its last row and column run on, so a window that is a step
//   larger than its frame shows the frame's edge there (ADR-0500).

@group(0) @binding(0)
var retained: texture_2d<f32>;

// Fullscreen oversized CCW triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let last = textureDimensions(retained) - vec2<u32>(1u);
    return textureLoad(retained, min(vec2<u32>(position.xy), last), 0);
}
