// The geometry of a gradient: the triangles of a mesh, or a box in two parts
// (`include/box_parts.wgsl`), whose middle has no edge of its own, as a mesh has none.

struct GradientCorner {
    /// The corner's place in the instance's bounds, 0 to 1 and past them by a box's fringe.
    uv: vec2<f32>,
    /// The instance's stop-count word, with `GRADIENT_MESH_BIT` also in the middle of a box.
    word: u32,
}

fn gradientCorner(
    position: vec2<f32>,
    word: u32,
    size: vec2<f32>,
    linear: vec4<f32>,
    radii_x: vec4<f32>,
    radii_y: vec4<f32>,
) -> GradientCorner {
    if (word & GRADIENT_MESH_BIT) != 0u {
        return GradientCorner(position, word);
    }
    let fringe = boxFringe(linear);
    var middle = squareMiddle(vec4<f32>(0.0), radii_x, radii_y, fringe);
    if all(radii_x == radii_y) {
        middle = roundMiddle(radii_x, 0.0, fringe);
    }
    let corner = boxCorner(position, size, linear, middle, false);
    return GradientCorner(corner.uv, word | select(0u, GRADIENT_MESH_BIT, corner.flags != 0u));
}
