// The image of `texture_image.wgsl` as `include/fragment_weighted.wgsl` blends it, by the mode of
// its draw (ADR-0527 §2).

fn weightedBlendMode(in: VertexOutput) -> u32 {
    return (in.read >> READ_MODE_SHIFT) & 31u;
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    var shaded: ShadedFragment;
    shaded.color = sampledImage(in);
    shaded.coverage = clipAlphaFromTable(in.position.xy, in.world_pos, in.clip_id, in.clip_place);
    return shaded;
}
