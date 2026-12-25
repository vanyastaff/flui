// A scissor packed by `pack_texel_scissor` (`record/instancing.rs`) as four u16 attachment
// texels, `[left | top << 16, right | bottom << 16]`, applied by clamping a vertex: for an
// axis-aligned quad the clamped quad rasterizes exactly the texels inside both (ADR-0427 §3).

fn unpackTexelScissor(packed: vec2<u32>) -> vec4<f32> {
    return vec4<f32>(
        f32(packed.x & 0xffffu),
        f32(packed.x >> 16u),
        f32(packed.y & 0xffffu),
        f32(packed.y >> 16u),
    );
}

/// `device` clamped into the scissor, both in device pixels; `root_origin` is
/// the device position of the attachment's texel (0, 0).
fn clampToTexelScissor(device: vec2<f32>, packed: vec2<u32>, root_origin: vec2<f32>) -> vec2<f32> {
    let scissor = unpackTexelScissor(packed);
    return clamp(device - root_origin, scissor.xy, scissor.zw) + root_origin;
}

/// Whether the scissor cuts nothing of the box `[left, top, width, height]`, in device pixels.
fn texelScissorHolds(box: vec4<f32>, packed: vec2<u32>, root_origin: vec2<f32>) -> bool {
    let scissor = unpackTexelScissor(packed);
    let near = box.xy - root_origin;
    return all(near >= scissor.xy) && all(near + box.zw <= scissor.zw);
}
