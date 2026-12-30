// The vertices of an image over a rounded box, a mesh's triangles or a textured mesh, and what
// cuts and colours it there. `image_shader_tiles.wgsl` stands in its place for a path.
//
// Prepended with `include/vertex_blend.wgsl`.

// What the pipeline draws: the parts of `shadeFragment` its geometry has no use for are not in the
// shader the card runs (`image_fill_constants`). A mesh's triangles are its coverage, so the
// rounded box cuts a quad alone, and a textured mesh alone has vertex colours.
override cut_by_box: bool = true;
override may_have_vertex_colors: bool = true;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    // `stepsThrough` the map of the box.
    @location(1) @interpolate(flat) steps: vec4<f32>,
    // Where the image is sampled, from the bounds' origin: the fragment's own place, or a
    // textured mesh's interpolated texture coordinate.
    @location(2) shader_pos: vec2<f32>,
    // A textured mesh's interpolated vertex colour, premultiplied.
    @location(3) vertex_color: vec4<f32>,
    // The viewport's headroom, handed on so the fragment stage binds no uniform
    // buffer for it: a device may allow only two per stage.
    @location(4) @interpolate(flat) headroom: f32,
    // The middle of the box (`middleInPass`).
    @location(5) @interpolate(flat) middle: vec2<f32>,
}

fn shapeVertex(local_pos: vec2<f32>, shader_pos: vec2<f32>, color: vec4<f32>) -> VertexOutput {
    var out = buildVertexOutput(local_pos);
    let box = vec4<f32>(0.0, 0.0, img_u.bounds.zw);
    out.steps = stepsThrough(img_u.transform);
    out.middle = middleInPass(img_u.transform, img_u.transform_translate.xy, box, viewport.root_origin);
    out.shader_pos = shader_pos;
    out.vertex_color = color;
    return out;
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let ux = array<f32, 6>(0.0, 1.0, 0.0, 1.0, 1.0, 0.0);
    let uy = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    let unit = vec2<f32>(ux[vi], uy[vi]);
    let fringe_device = 1.5;
    let col0_len = max(length(img_u.transform.xy), 1e-18);
    let col1_len = max(length(img_u.transform.zw), 1e-18);
    let size_safe = max(img_u.bounds.zw, vec2<f32>(1e-6));
    let expand = vec2<f32>(fringe_device / col0_len, fringe_device / col1_len) / size_safe;
    let local_pos = (unit * (1.0 + 2.0 * expand) - expand) * img_u.bounds.zw;
    return shapeVertex(local_pos, local_pos, vec4<f32>(1.0));
}

@vertex
fn vs_mesh(@location(0) unit: vec2<f32>) -> VertexOutput {
    let local_pos = unit * img_u.bounds.zw;
    return shapeVertex(local_pos, local_pos, vec4<f32>(1.0));
}

@vertex
fn vs_textured_mesh(
    @location(0) unit: vec2<f32>,
    @location(1) shader_point: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> VertexOutput {
    return shapeVertex(unit * img_u.bounds.zw, shader_point, color);
}

fn sampledPoint(in: VertexOutput) -> vec2<f32> {
    return in.shader_pos;
}

fn shapeCoverage(in: VertexOutput) -> f32 {
    if (!cut_by_box) {
        return 1.0;
    }
    let half = img_u.bounds.zw * 0.5;
    let place = placeInBox(in.steps, in.middle, in.clip_position.xy);
    return ellipticalRoundedBoxCoverage(
        place.p,
        place.derivatives,
        half,
        img_u.corner_radii,
        img_u.corner_radii_y,
    );
}

fn withVertexColor(in: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    if (may_have_vertex_colors && (img_u.flags.w & FLAG_VERTEX_COLORS) != 0u) {
        return blendVertexColor(color, in.vertex_color, img_u.corner_radii, img_u.image_meta.w);
    }
    return color;
}
