// One pass of a morphological filter: the greatest (dilate) or the least (erode) of a few samples
// along one axis of a premultiplied RGBA texture, channel by channel, as Impeller's
// `morphology_filter.frag` takes them.
//
// A whole kernel is several of these passes, each with a window as many times wider than the one
// before as it takes samples; `record::morph_plan` plans them.
//
// The source may be a part of a texture that other filters share, so no sample leaves `frame`.

struct MorphUniforms {
    /// From a texel written to the one of the source under it.
    shift: vec2<i32>,
    /// 0 for samples across, 1 for samples down.
    down: i32,
    /// 0 for the greatest, 1 for the least.
    op: i32,
    /// The first and the last texel of the source that hold content: past them lies transparency, which
    /// is what makes an erosion shrink at the edge of the content.
    content: vec4<i32>,
    /// The first and the last texel of the source: a place past them reads the nearest of them.
    frame: vec4<i32>,
    /// Where the samples lie, in texels from the one written: the first, the
    /// step to the next, the last, and how many there are.
    samples: vec4<i32>,
}

@group(0) @binding(0)
var<uniform> u: MorphUniforms;

@group(0) @binding(1)
var src_texture: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
}

// Fullscreen oversized CCW triangle synthesized from `vertex_index` (0..3).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let x = f32(vertex_index & 2u);
    let y = f32((vertex_index << 1u) & 2u);
    var out: VertexOutput;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let is_least = u.op != 0;
    let middle = vec2<i32>(in.position.xy) + u.shift;
    let along = vec2<i32>(1 - u.down, u.down);

    // The least begins at the greatest half float, so that a colour past 1.0 stays; alpha ends at 1.
    var extreme = select(
        vec4<f32>(0.0),
        vec4<f32>(65504.0, 65504.0, 65504.0, 1.0),
        is_least,
    );
    for (var i = 0; i < u.samples.w; i++) {
        let place = middle + along * min(u.samples.x + i * u.samples.y, u.samples.z);
        let is_inside = all(place >= u.content.xy) && all(place <= u.content.zw);
        let texel = select(
            vec4<f32>(0.0),
            textureLoad(src_texture, clamp(place, u.frame.xy, u.frame.zw), 0),
            is_inside,
        );
        extreme = select(max(extreme, texel), min(extreme, texel), is_least);
    }
    return extreme;
}
