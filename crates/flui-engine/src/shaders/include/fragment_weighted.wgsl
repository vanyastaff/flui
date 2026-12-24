// Fragment entry point of the modes that take the weight of what is under them from the shader
// (`SourceFactor`, `shaders/keys.rs`; ADR-0527).
//
// Requires `wgpu::Features::DUAL_SOURCE_BLENDING` and the `enable
// dual_source_blending;` directive each assembly prepends. The pipeline's
// blend state is `src_factor = F`, `dst_factor = Src1`, `Add` (`weighted_blend_state`,
// `pipelines/variants.rs`), with the factor `F` of the mode (`SourceFactor`), so the blender
// computes `src0 * F + dst * src1`. With the draw's mode giving `S` (the source term at
// full coverage) and `W` (the destination's weight at full coverage), the
// coverage-correct result `mix(dst, S * F + dst * W, coverage)` is
// `coverage * S * F + dst * (1 - coverage + coverage * W)`, which the two
// sources below carry. No branch reads a derivative: `shadeFragment` takes
// them before it branches.
//
// The module this is appended to supplies `VertexOutput`, `shadeFragment`
// and `weightedBlendMode`, which reads the draw's mode: a path's from its
// batch's clip uniform, a gradient's from its instance flags, an image's from its
// instance's read. The numbers of the modes are those of `weighted_modes.wgsl`, or of
// `blend_math.wgsl` where the module has it.

struct WeightedSources {
    /// The source term, scaled by coverage.
    @location(0) @blend_src(0) color: vec4<f32>,
    /// The fraction of the destination that survives.
    @location(0) @blend_src(1) destination_weight: vec4<f32>,
}

/// The source as it is where nothing cuts it.
fn wholeSource(shaded: ShadedFragment) -> vec4<f32> {
    return premultipliedSource(ShadedFragment(shaded.color, 1.0));
}

@fragment
fn fs_main(input: VertexOutput) -> WeightedSources {
    let shaded = shadeFragment(input);
    let coverage = shaded.coverage;
    let source = wholeSource(shaded);

    var term = source;
    var weight = vec4<f32>(0.0);
    switch weightedBlendMode(input) {
        case BLEND_SRC, BLEND_SRC_IN, BLEND_SRC_OUT: {}
        case BLEND_DST: {
            term = vec4<f32>(0.0);
            weight = vec4<f32>(1.0);
        }
        case BLEND_DST_OVER: {
            weight = vec4<f32>(1.0);
        }
        case BLEND_DST_IN: {
            term = vec4<f32>(0.0);
            weight = vec4<f32>(source.a);
        }
        case BLEND_DST_ATOP: {
            weight = vec4<f32>(source.a);
        }
        case BLEND_DST_OUT: {
            term = vec4<f32>(0.0);
            weight = vec4<f32>(1.0 - source.a);
        }
        case BLEND_XOR: {
            weight = vec4<f32>(1.0 - source.a);
        }
        case BLEND_MODULATE: {
            term = vec4<f32>(0.0);
            weight = source;
        }
        case BLEND_MULTIPLY: {
            weight = vec4<f32>(1.0 - source.a) + source;
        }
        // Nothing of the source, and the destination kept outside the
        // coverage; a number no such mode has draws as `Clear` too.
        case BLEND_CLEAR, default: {
            term = vec4<f32>(0.0);
        }
    }

    var sources: WeightedSources;
    sources.color = coverage * term;
    sources.destination_weight = vec4<f32>(1.0 - coverage) + coverage * weight;
    return sources;
}
