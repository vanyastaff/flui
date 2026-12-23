// The clip of a draw nothing cuts but its scissor: the compiler folds it to 1.

fn clipAlpha(attachment_pos: vec2<f32>, world_pos: vec2<f32>, shape: ClipShape) -> f32 {
    return 1.0;
}

fn clipAlphaFromTable(attachment_pos: vec2<f32>, world_pos: vec2<f32>, clip_id: u32) -> f32 {
    return 1.0;
}
