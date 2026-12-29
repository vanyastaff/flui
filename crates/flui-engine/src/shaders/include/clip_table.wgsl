// The shapes the draws of a segment are cut by, each held once
// (`record::clip_table`). Entry 0 is no clip.
const CLIP_ENTRIES: u32 = 160u;

struct ClipTableUniform {
    entries: array<ClipShape, CLIP_ENTRIES>,
};

@group(2) @binding(0)
var<uniform> clip_table: ClipTableUniform;

/// Where a vertex lies from the middle of the clip of its draw, for `clipAlphaFromTable`. A pixel
/// has it interpolated, so one in the middle reads nothing of the table.
fn placeInClip(clip_id: u32, world_pos: vec2<f32>) -> vec2<f32> {
    let entry = min(clip_id, CLIP_ENTRIES - 1u);
    return placeInShape(clip_table.entries[entry].axes, clip_table.entries[entry].middle, world_pos);
}

/// `clipAlpha` of a draw that names its shape in the table.
fn clipAlphaFromTable(attachment_pos: vec2<f32>, world_pos: vec2<f32>, clip_id: u32, place: vec2<f32>) -> f32 {
    var coverage = 1.0;
    if may_be_clipped {
        if readsClipMask() {
            coverage = finalClipCoverage(attachment_pos);
        } else if !isInMiddle(place) {
            coverage = clipShapeCoverage(clip_table.entries[min(clip_id, CLIP_ENTRIES - 1u)], world_pos);
        }
    }
    if may_be_clipped && coverage <= 0.0 {
        discard;
    }
    return coverage;
}
