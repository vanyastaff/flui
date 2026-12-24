// The shapes the draws of a segment are cut by, each held once
// (`record::clip_table`). Entry 0 is no clip.
struct ClipTableUniform {
    entries: array<ClipShape, 64>,
};

@group(2) @binding(0)
var<uniform> clip_table: ClipTableUniform;

/// `clipAlpha` of a draw that names its shape in the table.
fn clipAlphaFromTable(attachment_pos: vec2<f32>, world_pos: vec2<f32>, clip_id: u32) -> f32 {
    let entry = min(clip_id, 63u);
    var coverage = 1.0;
    if readsClipMask() {
        coverage = finalClipCoverage(attachment_pos);
    } else if clip_id != 0u && !isInMiddle(clip_table.entries[entry].axes, clip_table.entries[entry].middle, world_pos) {
        coverage = clipShapeCoverage(clip_table.entries[entry], world_pos);
    }
    if coverage <= 0.0 {
        discard;
    }
    return coverage;
}
