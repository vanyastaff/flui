// A quad mixed with a copy of what is under it, by a mode the blender cannot mix by or whose edge it
// cannot (ADR-0429 §4). The quad shows a layer, a filter or a shadow of the frame graph, which has no
// gain map: the copy is bound in its place.
//
// Of `texture_image.wgsl`, whose second level such a quad does not read: `far.xy` is the root pixel
// that the first texel of the copy holds, and `far.z` is not zero where the texels are the coverage of
// a shape in one colour, a shadow's (`TexelRead::mixed_with_a_copy`). Needs `blend_math.wgsl` beside it.

override clamp_plus: bool = true;

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let color = sampledTexel(in);
    let source = color * in.tint;
    let texel = vec2<i32>(floor(in.world_pos) - in.far.xy);
    let beneath = textureLoad(image_gain_map, texel, 0);
    let mode = (in.read >> READ_MODE_SHIFT) & 31u;
    var mixed: vec4<f32>;
    if (in.far.z != 0.0) {
        mixed = blend_porter_duff_covered(mode, source, color.a, beneath, clamp_plus);
    } else {
        mixed = blend_composite(mode, source, beneath, clamp_plus);
    }
    // The part of the pixel the clip leaves chooses between what was there and all of the mixture:
    // less of the source is not the same under a mode such as `Src` or `DstIn`.
    return mix(beneath, mixed, imageCoverage(in, in.position.xy));
}
