import package::color_filter::{ImageSourceFilter, filter_mode, filter_matrix, filter_gamma, premultiplied, straightened};

struct ImageSourceFilters {
    count: u32,
    @align(16) stages: array<ImageSourceFilter, 16>,
}

@group(3) @binding(0) var<uniform> source_filters: ImageSourceFilters;

// The kinds of a stage, as `image_source_filter.wgsl` numbers them. No sprite has several filters.
const STAGE_MODE: u32 = 0u;
const STAGE_GAMMA: u32 = 2u;
const STAGE_MODE_THEN_MATRIX: u32 = 4u;

// The colour filters of a draw, one after another, over its premultiplied sample, before the tint.
//
// The uniform holds `count` stages, and what follows them in its binding is of other draws.
fn filterSampledImage(sampled: vec4<f32>) -> vec4<f32> {
    var color = sampled;
    for (var i = 0u; i < source_filters.count; i = i + 1u) {
        // Each member is read where it is used: a copy of the whole stage, matrix and all, out of an array
        // indexed at run time crashes the shader compiler of Adreno drivers (Galaxy S21, Android 15).
        let kind = source_filters.stages[i].kind;
        if kind == STAGE_MODE || kind == STAGE_MODE_THEN_MATRIX {
            color = filter_mode(
                premultiplied(source_filters.stages[i].color),
                color,
                source_filters.stages[i].mode,
            );
        }
        if kind == STAGE_GAMMA {
            color = filter_gamma(straightened(color), source_filters.stages[i].mode);
        } else if kind != STAGE_MODE {
            color = filter_matrix(
                straightened(color),
                source_filters.stages[i].matrix,
                source_filters.stages[i].offset,
            );
        }
    }
    return color;
}
