// Unclipped fast-path prelude over `include/sdf.wgsl`: `clipAlpha`, `clipAlphaFromTable`,
// and `finalClipCoverage` fold to compile-time `1.0` so unclipped runs pay zero clip ALU.

fn finalClipCoverage(attachment_pos: vec2<f32>) -> f32 {
    return 1.0;
}

fn clipAlpha(
    attachment_pos: vec2<f32>,
    world_pos: vec2<f32>,
    world_derivatives: ScreenDerivatives,
    clip_bounds: vec4<f32>,
    clip_radii: vec4<f32>,
    clip_radii_y: vec4<f32>,
    clip_kind_packed: u32,
    device_to_local: vec4<f32>,
    local_origin: vec4<f32>,
) -> f32 {
    return 1.0;
}

fn clipAlphaFromTable(attachment_pos: vec2<f32>, world_pos: vec2<f32>, clip_id: u32) -> f32 {
    return 1.0;
}
