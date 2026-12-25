// The image source of a draw with no colour filter, in place of
// `image_source_filter.wgsl`.

fn filterSampledImage(premultiplied: vec4<f32>) -> vec4<f32> {
    return premultiplied;
}
