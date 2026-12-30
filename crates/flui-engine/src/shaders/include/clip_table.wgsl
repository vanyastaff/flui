// The shapes the draws of a segment are cut by, each held once
// (`record::clip_table`). Entry 0 is no clip.
const CLIP_ENTRIES: u32 = 160u;

struct ClipTableUniform {
    entries: array<ClipShape, CLIP_ENTRIES>,
};

@group(2) @binding(0)
var<uniform> clip_table: ClipTableUniform;

/// The shape `clip_id` names.
///
/// Each member is read by itself: a copy of the whole shape, out of an array indexed at run time, comes
/// out with wrong numbers once it is handed to a function on Adreno drivers (Galaxy S21, Android 15).
fn clipInTable(clip_id: u32) -> ClipShape {
    let entry = min(clip_id, CLIP_ENTRIES - 1u);
    return ClipShape(
        clip_table.entries[entry].first,
        clip_table.entries[entry].last,
        clip_table.entries[entry].radii_x,
        clip_table.entries[entry].radii_y,
        clip_table.entries[entry].axes,
        clip_table.entries[entry].turn_down,
        clip_table.entries[entry].turn_across,
        clip_table.entries[entry].kind,
        clip_table.entries[entry].middle,
    );
}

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
            coverage = clipShapeCoverage(clipInTable(clip_id), world_pos);
        }
    }
    if may_be_clipped && coverage <= 0.0 {
        discard;
    }
    return coverage;
}
