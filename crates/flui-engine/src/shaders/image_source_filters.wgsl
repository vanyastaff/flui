import package::color_filter::{ImageSourceFilter, filter_mode, matrix_of, gamma_of, premultiplied, straightened};

struct ImageSourceFilters {
    count: u32,
    @align(16) stages: array<ImageSourceFilter, 16>,
}

@group(3) @binding(0) var<uniform> source_filters: ImageSourceFilters;

// The kinds of a stage, as `image_source_filter.wgsl` numbers them. No sprite has several filters.
const STAGE_MODE: u32 = 0u;
const STAGE_MATRIX: u32 = 1u;
const STAGE_GAMMA: u32 = 2u;

// The colour filters of a draw, one after another, over its premultiplied sample, before the tint.
//
// Matrices and gammas read straight colours, so the colour stays one from stage to stage. The uniform
// holds `count` stages, and what follows them in its binding is of other draws.
fn filterSampledImage(sampled: vec4<f32>) -> vec4<f32> {
    var straight = straightened(sampled);
    for (var i = 0u; i < source_filters.count; i = i + 1u) {
        // Each member is read where it is used: a copy of the whole stage, matrix and all, out of an array
        // indexed at run time crashes the shader compiler of Adreno drivers (Galaxy S21, Android 15).
        if source_filters.stages[i].kind == STAGE_MATRIX {
            let made = matrix_of(straight, source_filters.stages[i].matrix, source_filters.stages[i].offset);
            // A transparent colour is black to the next stage.
            straight = select(vec4<f32>(0.0), made, made.a > 0.0);
        } else if source_filters.stages[i].kind == STAGE_GAMMA {
            straight = gamma_of(straight, source_filters.stages[i].mode);
        } else {
            straight = straightened(filter_mode(
                premultiplied(source_filters.stages[i].color),
                premultiplied(straight),
                source_filters.stages[i].mode,
            ));
        }
    }
    return premultiplied(straight);
}
