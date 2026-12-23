// In place of `clip_mask_read.wgsl` in a pass that binds no coverage mask: the
// early-Z pass takes only draws their scissor or their shape cuts.

fn readsClipMask() -> bool {
    return false;
}

fn finalClipCoverage(attachment_pos: vec2<f32>) -> f32 {
    return 1.0;
}
