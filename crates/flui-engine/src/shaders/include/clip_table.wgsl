// The rounded shapes the draws of a segment are cut by, each held once
// (`record::clip_table`). Entry 0 is no clip.
struct ClipTableUniform {
    entries: array<ClipShape, 64>,
};

@group(2) @binding(0)
var<uniform> clip_table: ClipTableUniform;

/// `clipAlpha` of a draw that names its shape in the table.
fn clipAlphaFromTable(attachment_pos: vec2<f32>, world_pos: vec2<f32>, clip_id: u32) -> f32 {
    var coverage = 1.0;
    if readsClipMask() {
        coverage = finalClipCoverage(attachment_pos);
    } else if clip_id != 0u {
        coverage = clipShapeCoverage(clip_table.entries[min(clip_id, 63u)], world_pos);
    }
    if coverage <= 0.0 {
        discard;
    }
    return coverage;
}
