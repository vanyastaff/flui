// Compact 68-byte axis-aligned antialiased rounded box or concentric band for
// painter's-order early-Z pass 2: no affine transform; its clip slot and
// scissor ride in the instance so runs under different clips share one draw
// (ADR-0427 §3). The clipped variant evaluates the clip table, the unclipped
// one folds `clipAlphaFromTable` to 1.

struct VertexInput {
    /// The name of a corner (`include/box_parts.wgsl`).
    @location(0) position: vec2<f32>,
}

struct InstanceInput {
    @location(2) bounds: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) corner_radii: vec4<f32>,
    @location(5) depth_z: f32,
    @location(6) stroke_width: f32,
    @location(7) clip_id: u32,
    @location(8) scissor: vec2<u32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    /// Where the middle of the box lies, in device pixels from the first texel of the pass.
    @location(1) @interpolate(flat) middle: vec2<f32>,
    @location(2) @interpolate(flat) rect_size: vec2<f32>,
    @location(3) @interpolate(flat) corner_radii: vec4<f32>,
    @location(4) world_pos: vec2<f32>,
    @location(5) @interpolate(flat) stroke_width: f32,
    // The slot of the clip table, and `BOX_FLAG_MIDDLE` or none.
    @location(6) @interpolate(flat) clip_and_flags: vec2<u32>,
    @location(7) clip_place: vec2<f32>,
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
    let radii = instance.corner_radii;
    let width = instance.stroke_width;
    var middle = roundMiddle(radii, width, BOX_FRINGE);
    // The scissor clamps each corner by itself, which moves a cut corner of the octagon past
    // the arc.
    if !texelScissorHolds(instance.bounds, instance.scissor, viewport.root_origin) {
        middle = squareMiddle(vec4<f32>(width), radii, radii, BOX_FRINGE);
    }
    let corner = boxCorner(
        vertex.position,
        instance.bounds.zw,
        vec4<f32>(1.0, 0.0, 0.0, 1.0),
        middle,
        width > 0.0,
    );
    let device_pos = clampToTexelScissor(
        corner.uv * instance.bounds.zw + instance.bounds.xy,
        instance.scissor,
        viewport.root_origin,
    );

    let clip_x = ((device_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((device_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    out.position = vec4<f32>(clip_x, clip_y, instance.depth_z, 1.0);
    out.color = instance.color;
    out.middle = roundedToFloat(instance.bounds.xy - viewport.root_origin) + 0.5 * instance.bounds.zw;
    out.rect_size = instance.bounds.zw;
    out.corner_radii = instance.corner_radii;
    out.world_pos = device_pos;
    out.clip_place = placeInClip(instance.clip_id, device_pos);
    out.stroke_width = instance.stroke_width;
    out.clip_and_flags = vec2<u32>(instance.clip_id, corner.flags);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let p = in.position.xy - in.middle;
    let derivatives = ScreenDerivatives(vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0));
    let clip_alpha =
        clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_and_flags.x, in.clip_place);
    if (in.clip_and_flags.y & BOX_FLAG_MIDDLE) != 0u {
        return vec4<f32>(in.color.rgb, in.color.a * clip_alpha);
    }
    // The pass takes no box its map turns, leans or stretches (`is_compact_rounded_rect`).
    let half = in.rect_size * 0.5;
    let alpha =
        roundedBoxCoverage(p, derivatives, half, in.corner_radii, in.stroke_width, true);
    return vec4<f32>(in.color.rgb, in.color.a * alpha * clip_alpha);
}
