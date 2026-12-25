import package::color_filter::{ImageSourceFilter, filter_mode, filter_sprite_mode, filter_matrix, filter_gamma};
@group(3) @binding(0) var<uniform> source_filter: ImageSourceFilter;

// The colour filter of a draw over its interpolated premultiplied sample, before
// the tint: what a filter layer over the same image computes.
fn filterSampledImage(premultiplied: vec4<f32>) -> vec4<f32> {
    if source_filter.kind == 0u {
        return filter_mode(source_filter.color, premultiplied, source_filter.mode);
    }
    if source_filter.kind == 3u {
        return filter_sprite_mode(premultiplied, source_filter.color, source_filter.mode);
    }
    var rgb = vec3<f32>(0.0);
    if premultiplied.a > 0.0 {
        rgb = premultiplied.rgb / premultiplied.a;
    }
    let straight = vec4<f32>(rgb, premultiplied.a);
    if source_filter.kind == 1u {
        return filter_matrix(straight, source_filter.matrix, source_filter.offset);
    }
    return filter_gamma(straight, source_filter.mode);
}
