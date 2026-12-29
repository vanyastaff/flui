// A cube of flat colours, one of whose faces shows the interface.

struct Scene {
    view: mat4x4<f32>,
}

@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var interface_texture: texture_2d<f32>;
@group(0) @binding(2) var interface_sampler: sampler;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
    @location(1) @interpolate(flat) face: u32,
}

// Six corners a face: two triangles, wound the same way seen from outside.
@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Corner {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(1.0, 0.0),
    );
    let face = index / 6u;
    let at = corners[index % 6u];
    let across = at.x * 2.0 - 1.0;
    let up = 1.0 - at.y * 2.0;
    var place: vec3<f32>;
    switch face {
        case 0u: { place = vec3<f32>(across, up, 1.0); }
        case 1u: { place = vec3<f32>(1.0, up, -across); }
        case 2u: { place = vec3<f32>(-across, up, -1.0); }
        case 3u: { place = vec3<f32>(-1.0, up, across); }
        case 4u: { place = vec3<f32>(across, 1.0, -up); }
        default: { place = vec3<f32>(across, -1.0, up); }
    }
    return Corner(scene.view * vec4<f32>(place, 1.0), at, face);
}

@fragment
fn fragment(corner: Corner) -> @location(0) vec4<f32> {
    // Sampled before the branch: a derivative is taken in uniform control flow.
    let picture = textureSample(interface_texture, interface_sampler, corner.at);
    var colours = array<vec3<f32>, 6>(
        vec3<f32>(0.80, 0.82, 0.86), vec3<f32>(0.75, 0.25, 0.20), vec3<f32>(0.20, 0.55, 0.35),
        vec3<f32>(0.85, 0.60, 0.15), vec3<f32>(0.35, 0.40, 0.70), vec3<f32>(0.30, 0.30, 0.32),
    );
    let colour = colours[corner.face];
    if corner.face != 0u {
        return vec4<f32>(colour, 1.0);
    }
    // Light over light: the picture is encoded, and premultiplied by its alpha.
    let interface = light_of(picture.rgb / max(picture.a, 0.001)) * picture.a;
    return vec4<f32>(interface + colour * (1.0 - picture.a), 1.0);
}

// The light of a colour encoded as sRGB encodes it.
fn light_of(encoded: vec3<f32>) -> vec3<f32> {
    let high = pow((encoded + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, encoded / 12.92, encoded <= vec3<f32>(0.04045));
}
