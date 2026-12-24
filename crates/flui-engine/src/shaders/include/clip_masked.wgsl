// The clip of a draw that is cut by its mask alone: one that isolates its
// coverage, or draws outside a segment. Nothing reads the shape it carries.

/// The mask's coverage of a pixel, which is discarded where it is none (see
/// `clipAlpha` in `clip.wgsl`).
fn clipMaskAlpha(attachment_pos: vec2<f32>) -> f32 {
    let coverage = finalClipCoverage(attachment_pos);
    if coverage <= 0.0 {
        discard;
    }
    return coverage;
}

fn clipAlpha(attachment_pos: vec2<f32>, world_pos: vec2<f32>, shape: ClipShape) -> f32 {
    return clipMaskAlpha(attachment_pos);
}

fn clipAlphaFromTable(attachment_pos: vec2<f32>, world_pos: vec2<f32>, clip_id: u32, place: vec2<f32>) -> f32 {
    return clipMaskAlpha(attachment_pos);
}

fn placeInClip(clip_id: u32, world_pos: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(0.0);
}
