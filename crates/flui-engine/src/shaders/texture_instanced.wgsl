// Textured affine quads. Consecutive compatible images may share a draw;
// texture, blend and scissor changes preserve recording order.

// Vertex input (shared unit quad: [0,0] to [1,1])
struct VertexInput {
    @location(0) position: vec2<f32>,  // Quad corner [0 to 1]
}

// Instance input (96 bytes per image quad)
struct InstanceInput {
    @location(2) origin_and_x: vec4<f32>, // [ox, oy, xx, xy] device quad
    @location(3) src_uv: vec4<f32>,        // [u_min, v_min, u_max, v_max] in 0-1 range
    @location(4) tint: vec4<f32>,          // premultiplied [r, g, b, a] in 0-1 range
    @location(5) axis_y: vec2<f32>,        // [yx, yy] device quad
    @location(6) clip_and_read: vec2<u32>, // [clip_id, read], the read as `READ_*` packs it
    @location(7) near: vec4<f32>,          // UV of the first and the last texel centre read of a level
    @location(8) far: vec4<f32>,           // the same of the level after it
}

// Vertex output / Fragment input
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,            // Texture coordinates
    @location(1) @interpolate(flat) tint: vec4<f32>,
    @location(2) world_pos: vec2<f32>,     // Device-pixel position for the clip SDF
    @location(3) @interpolate(flat) clip_id: u32,
    @location(4) @interpolate(flat) read: u32,
    @location(5) @interpolate(flat) near: vec4<f32>,
    @location(6) @interpolate(flat) far: vec4<f32>,
    // The viewport's headroom, handed on so the fragment stage binds no uniform
    // buffer for it: a device may allow only two per stage.
    @location(7) @interpolate(flat) headroom: f32,
    @location(8) clip_place: vec2<f32>,
}

// Viewport uniform (for screen-space to clip-space conversion)
struct Viewport {
    size: vec2<f32>,      // Viewport size in pixels
    root_origin: vec2<f32>,
    // The window's headroom over SDR white, `1` with no presentation blit
    // (`GpuReplay::output_headroom`), read by an image's range. Its size makes the
    // block 32 bytes: WebGL2 and ANGLE bind a uniform block in multiples of 16.
    @size(16) headroom: f32,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

@group(1) @binding(0)
var texture_sampler: sampler;

@group(1) @binding(1)
var texture_view: texture_2d<f32>;

fn vertexStage(
    vertex: VertexInput,
    instance: InstanceInput,
) -> VertexOutput {
    var out: VertexOutput;

    let world_pos = instance.origin_and_x.xy
        + vertex.position.x * instance.origin_and_x.zw
        + vertex.position.y * instance.axis_y;

    // Convert to clip space [-1, 1]
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0; // Flip Y for screen coords

    out.position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);

    // Calculate UV coordinates from source UV and vertex position
    let u_min = instance.src_uv.x;
    let v_min = instance.src_uv.y;
    let u_max = instance.src_uv.z;
    let v_max = instance.src_uv.w;

    out.uv = vec2<f32>(
        mix(u_min, u_max, vertex.position.x),
        mix(v_min, v_max, vertex.position.y)
    );

    out.tint = instance.tint;

    // The clip is evaluated in device pixels, so hand the fragment the same
    // world position the vertex was placed at, before viewport projection.
    out.world_pos = world_pos;
    out.clip_place = placeInClip(instance.clip_and_read.x, world_pos);
    out.clip_id = instance.clip_and_read.x;
    out.read = instance.clip_and_read.y;
    out.near = instance.near;
    out.far = instance.far;
    out.headroom = viewport.headroom;

    return out;
}

// The clip's coverage folded into a tinted premultiplied colour, shared by every
// fragment entry over this vertex stage.
//
// The clip lookup discards a fragment it excludes outright, and nothing here
// discards another: a transparent texel is a write, because a blend mode that
// replaces the destination (`Clear`, `Src`, `SrcIn`, ...) changes the pixels its
// source left transparent. A second `discard` on the lookup's answer would also be an
// internal error of FXC, which optimises a release build's shaders on Direct3D 12.
fn fold_clip(source: vec4<f32>, in: VertexOutput) -> vec4<f32> {
    return source * clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(vertex, instance);
}
