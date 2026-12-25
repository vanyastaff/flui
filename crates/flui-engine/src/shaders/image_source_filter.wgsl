import package::color_filter::{ImageSourceFilter, filter_mode, filter_sprite_mode, filter_matrix, filter_gamma};
@group(3) @binding(0) var<uniform> source_filter: ImageSourceFilter;

// A premultiplied colour as straight RGBA, the space a matrix and a gamma
// transfer read.
fn straightened(premultiplied: vec4<f32>) -> vec4<f32> {
    var rgb = vec3<f32>(0.0);
    if premultiplied.a > 0.0 {
        rgb = premultiplied.rgb / premultiplied.a;
    }
    return vec4<f32>(rgb, premultiplied.a);
}

// The colour filter of a draw over its interpolated premultiplied sample, before
// the tint: what a filter layer over the same image computes. Kind 4 is a blend
// followed by a matrix over the blended pixel (`ColorFilter::ModeThenMatrix`).
fn filterSampledImage(premultiplied: vec4<f32>) -> vec4<f32> {
    if source_filter.kind == 0u {
        return filter_mode(source_filter.color, premultiplied, source_filter.mode);
    }
    if source_filter.kind == 3u {
        return filter_sprite_mode(premultiplied, source_filter.color, source_filter.mode);
    }
    if source_filter.kind == 4u {
        let blended = filter_mode(source_filter.color, premultiplied, source_filter.mode);
        return filter_matrix(straightened(blended), source_filter.matrix, source_filter.offset);
    }
    let straight = straightened(premultiplied);
    if source_filter.kind == 1u {
        return filter_matrix(straight, source_filter.matrix, source_filter.offset);
    }
    return filter_gamma(straight, source_filter.mode);
}
