// Instanced rounded box whose corners are ellipses, four independent `(rx, ry)`
// (`EllipticalRectInstance`, ADR-0427 §1): the light variant beside
// `rect_instanced.wgsl`, so a box with circular corners keeps the cheaper
// one-radius field.
//
// The vertex stage is `rect_instanced.wgsl`'s: local bounds under a full 2x3
// affine, the quad grown by a 1.5 device-pixel fringe. The fragment measures
// in local units the distance to the box intersected with each corner's
// ellipse wherever the point lies in that corner's radius box. Every radius box
// is consulted, not only the quadrant's, since an elliptical corner may reach
// past the box's midpoint (`RRect::contains` reads the corners the same way).

struct VertexInput {
    @location(0) position: vec2<f32>,
}

// Per-instance data, 96 bytes.
struct InstanceInput {
    @location(2) bounds: vec4<f32>,              // [x_local, y_local, width_local, height_local]
    @location(3) color: vec4<f32>,               // [r, g, b, a] in 0-1 range
    @location(4) radii_x: vec4<f32>,             // [tl, tr, br, bl] horizontal semi-axes
    @location(5) radii_y: vec4<f32>,             // [tl, tr, br, bl] vertical semi-axes
    @location(6) transform: vec4<f32>,           // 2x2 linear affine col-major: [a, b, c, d]
    @location(7) transform_translate: vec2<f32>, // [tx, ty]
    @location(8) clip_id: u32,                   // index into @group(2) clip_table (0 = unclipped)
    @location(9) shape_flags: u32,               // RECT_FLAG_ALIASED
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) rect_size: vec2<f32>,
    @location(3) @interpolate(flat) radii_x: vec4<f32>,
    @location(4) @interpolate(flat) radii_y: vec4<f32>,
    @location(5) world_pos: vec2<f32>,
    @location(6) @interpolate(flat) clip_id: u32,
    @location(7) @interpolate(flat) shape_flags: u32,
}

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;
    // The fringe is 1.5 device pixels on each axis, in local units.
    let fringe_device = 1.5;
    let col0_len = length(instance.transform.xy);
    let col1_len = length(instance.transform.zw);
    let size_safe = max(instance.bounds.zw, vec2<f32>(1e-6, 1e-6));
    let margin_local = vec2<f32>(
        fringe_device / max(col0_len, 1e-6),
        fringe_device / max(col1_len, 1e-6),
    );
    let expand = margin_local / size_safe;
    let exp_pos = vertex.position * (1.0 + 2.0 * expand) - expand;
    let local_pos = exp_pos * instance.bounds.zw + instance.bounds.xy;

    let m = mat2x2<f32>(instance.transform.xy, instance.transform.zw);
    let device_pos = m * local_pos + instance.transform_translate;

    let clip_x = ((device_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((device_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    out.position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.color = instance.color;
    // The expanded coordinate, so `(uv - 0.5) * rect_size` is the true
    // centred local position on the fringe too.
    out.uv = exp_pos;
    out.rect_size = instance.bounds.zw;
    out.radii_x = instance.radii_x;
    out.radii_y = instance.radii_y;
    out.world_pos = device_pos;
    out.clip_id = instance.clip_id;
    out.shape_flags = instance.shape_flags;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let p = (in.uv - 0.5) * in.rect_size;
    let aliased = (in.shape_flags & RECT_FLAG_ALIASED) != 0u;
    let half = in.rect_size * 0.5;
    // A box thinner than a device pixel covers its area (`subpixelShape`); an
    // aliased box keeps its size.
    let shape = subpixelShape(
        p,
        half,
        4.0 * half.x * half.y - CIRCLE_CORNER_CUT * dot(in.radii_x, in.radii_y),
        false,
    );
    let field = ellipticalRoundedBoxField(
        p,
        select(shape.grown, half, aliased),
        in.radii_x,
        in.radii_y,
    );
    // Both coverages are evaluated, so the derivatives `sdfToAlpha` takes
    // stay in uniform control flow.
    let alpha = select(
        subpixelCoverage(shape, sdfToAlpha(field.x, p, field.yz)),
        step(field.x, 0.0),
        aliased,
    );
    let clip_alpha = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id);
    return vec4<f32>(in.color.rgb, in.color.a * alpha * clip_alpha);
}
