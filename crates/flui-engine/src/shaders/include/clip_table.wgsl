// Per-segment deduplicated SDF clip table bound at @group(2) @binding(0).
// Slot 0 is always unclipped (kind.x == 0).

struct ClipTableEntry {
    bounds: vec4<f32>,
    radii: vec4<f32>,
    radii_y: vec4<f32>,
    device_to_local: vec4<f32>,
    local_origin: vec4<f32>,
    kind: vec4<u32>,
};

struct ClipTableUniform {
    entries: array<ClipTableEntry, 64>,
};

@group(2) @binding(0)
var<uniform> clip_table: ClipTableUniform;

fn clipAlphaFromTable(attachment_pos: vec2<f32>, world_pos: vec2<f32>, clip_id: u32) -> f32 {
    let entry = clip_table.entries[min(clip_id, 63u)];
    let packed_kind = entry.kind.x | select(0u, CLIP_HARD_BIT, entry.kind.z != 0u);
    return clipAlpha(
        attachment_pos,
        world_pos,
        entry.bounds,
        entry.radii,
        entry.radii_y,
        packed_kind,
        entry.device_to_local,
        entry.local_origin,
    );
}
