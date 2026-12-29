// Lays the interface over the whole target. The texture holds colours as sRGB encodes them,
// premultiplied by their alpha.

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

// Onto a target that stores encoded colours.
@fragment
fn encoded(corner: Corner) -> @location(0) vec4<f32> {
    return textureSample(interface_texture, interface_sampler, corner.at);
}

// Onto a target that stores light, or encodes what it is given.
@fragment
fn light(corner: Corner) -> @location(0) vec4<f32> {
    let picture = textureSample(interface_texture, interface_sampler, corner.at);
    if picture.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    // Beyond 0 and 1, where a texture of floats goes, the curve goes on on both sides.
    let colour = picture.rgb / picture.a;
    let size = abs(colour);
    let low = size / 12.92;
    let high = pow((size + 0.055) / 1.055, vec3<f32>(2.4));
    let decoded = sign(colour) * select(high, low, size <= vec3<f32>(0.04045));
    return vec4<f32>(decoded * picture.a, picture.a);
}
