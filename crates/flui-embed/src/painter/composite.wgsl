// Lays the interface over the whole target. Its colour is premultiplied by its alpha already.

@group(0) @binding(0) var interface_texture: texture_2d<f32>;
@group(0) @binding(1) var interface_sampler: sampler;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
}

// One triangle that holds the target.
@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Corner {
    let at = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Corner(vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0), at);
}

@fragment
fn fragment(corner: Corner) -> @location(0) vec4<f32> {
    return textureSample(interface_texture, interface_sampler, corner.at);
}
