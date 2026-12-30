import package::color_filter::{ImageSourceFilter, filter_mode, filter_matrix, filter_gamma, premultiplied, straightened};
@group(3) @binding(0) var<uniform> source_filter: ImageSourceFilter;

const FILTER_MODE: u32 = 0u;
const FILTER_GAMMA: u32 = 2u;
const FILTER_SPRITE_MODE: u32 = 3u;
// A blend followed by a matrix over the blended pixel (`ColorFilter::ModeThenMatrix`).
const FILTER_MODE_THEN_MATRIX: u32 = 4u;

// The colour filter of a draw over its interpolated premultiplied sample, before
// the tint: what a filter layer over the same image computes.
//
// The kinds share one call of the blend and one of the matrix: Direct3D's compiler writes each
// call out, and every formula of the blend with it.
fn filterSampledImage(sampled: vec4<f32>) -> vec4<f32> {
    let kind = source_filter.kind;
    var color = sampled;
    if kind == FILTER_MODE || kind >= FILTER_SPRITE_MODE {
        // The sample is what the filter's colour is blended over, but for a sprite, which is
        // blended over its colour (`Canvas::draw_atlas`).
        let of_filter = premultiplied(source_filter.color);
        let is_sprite = kind == FILTER_SPRITE_MODE;
        let source = select(of_filter, sampled, is_sprite);
        let destination = select(sampled, of_filter, is_sprite);
        color = filter_mode(source, destination, source_filter.mode);
        if kind != FILTER_MODE_THEN_MATRIX { return color; }
    }
    let straight = straightened(color);
    if kind == FILTER_GAMMA {
        return filter_gamma(straight, source_filter.mode);
    }
    return filter_matrix(straight, source_filter.matrix, source_filter.offset);
}
