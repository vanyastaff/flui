// A gradient that fills what is not a box, glyphs (`glyph_gradient.wgsl`) and paths
// (`path_tiles_gradient.wgsl`, `shape_instanced_gradient.wgsl`): its header among the stops
// (`GradientHeader`, `record/effects/gradient_header.rs`) and the colour it has at a place.

struct GradientHeader {
    // How far one unit of the space the vertices are placed in goes in the gradient's box.
    scale: f32,
    box_size: vec2<f32>,
    // The flags, the stop count and the first stop.
    ramp: vec3<u32>,
    geometry: vec4<f32>,
    focal: vec4<f32>,
}

// The header that stands at `header` of the stops, as long as two of them:
// [scale, box width, box height, flags], [stop count, stops back, 0, 0], the kind's geometry,
// a radial's focal circle.
fn gradientHeader(header: u32) -> GradientHeader {
    let first = gradientStopTexel(header * 2u);
    let second = gradientStopTexel(header * 2u + 1u);
    return GradientHeader(
        first.x,
        first.yz,
        vec3<u32>(u32(first.w), u32(second.x), header - u32(second.y)),
        gradientStopTexel(header * 2u + 2u),
        gradientStopTexel(header * 2u + 3u),
    );
}

// The colour `gradient` has at `at` in its box, straight alpha, dithered in the pixel
// `world_pos` lies in.
//
// Ink outside the box takes the colour of the nearest place in it. That place is kept off
// the box's edges by a share of its size, since a box's far edge is where a gradient that
// repeats begins again and one that is cut off ends.
fn gradientColorAt(gradient: GradientHeader, at: vec2<f32>, world_pos: vec2<f32>) -> vec4<f32> {
    let edge = gradient.box_size * 0.00006103515625;
    let place = clamp(at, edge, gradient.box_size - edge);
    let flags = gradient.ramp.x;
    let kind = (flags >> 5u) & 3u;
    let geometry = gradient.geometry;
    var along = vec2<f32>(0.0, 1.0);
    if (kind == 0u) {
        along.x = linearParameter(place, geometry.xyz);
    } else if (kind == 1u) {
        along = radialParameter(place, geometry.xy, geometry.z, gradient.focal);
    } else {
        along.x = sweepParameter(place - geometry.xy, geometry.zw);
    }
    let parameter = tiledParameter(along.x, along.y, flags & 3u);
    let color = interpolateGradientInSpace(
        parameter.x,
        gradient.ramp.y,
        gradient.ramp.z,
        gradientEncoding(flags),
        world_pos,
    );
    return vec4<f32>(color.rgb, color.a * parameter.y);
}
