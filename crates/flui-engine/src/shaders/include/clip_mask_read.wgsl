// The coverage mask a draw's group 0 may hold: a texel a pixel of the
// attachment. No sampler is required.
struct ClipMaskConsumer {
    origin_enabled: vec4<i32>,
};
@group(0) @binding(1) var final_clip_mask: texture_2d<f32>;
@group(0) @binding(2) var<uniform> final_clip_consumer: ClipMaskConsumer;

fn readsClipMask() -> bool {
    return final_clip_consumer.origin_enabled.z != 0;
}

fn finalClipCoverage(attachment_pos: vec2<f32>) -> f32 {
    var coverage = 1.0;
    if readsClipMask() {
        let texel = vec2<i32>(floor(attachment_pos)) - final_clip_consumer.origin_enabled.xy;
        let extent = vec2<i32>(textureDimensions(final_clip_mask));
        coverage = 0.0;
        if all(texel >= vec2<i32>(0)) && all(texel < extent) {
            coverage = textureLoad(final_clip_mask, texel, 0).r;
        }
    }
    return coverage;
}
