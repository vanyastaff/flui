// Fragment entry point: every mode whose result is the source times a factor of what is under it,
// and what is under it times a weight of the source, but for SrcOver (ADR-0527).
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
// batch's clip uniform, a gradient's from its instance flags. Each number is
// `blend_mode_number` of its mode (`shaders/blend_mode.rs`).

const BLEND_CLEAR: u32 = 0u;
const BLEND_SRC: u32 = 1u;
const BLEND_DST: u32 = 2u;
const BLEND_DST_OVER: u32 = 4u;
const BLEND_SRC_IN: u32 = 5u;
const BLEND_DST_IN: u32 = 6u;
const BLEND_SRC_OUT: u32 = 7u;
const BLEND_DST_OUT: u32 = 8u;
const BLEND_SRC_ATOP: u32 = 9u;
const BLEND_DST_ATOP: u32 = 10u;
const BLEND_XOR: u32 = 11u;
const BLEND_PLUS: u32 = 12u;
const BLEND_MODULATE: u32 = 13u;
const BLEND_SCREEN: u32 = 14u;
const BLEND_MULTIPLY: u32 = 24u;

struct WeightedSources {
    /// The source term, scaled by coverage.
    @location(0) @blend_src(0) color: vec4<f32>,
    /// The fraction of the destination that survives.
    @location(0) @blend_src(1) destination_weight: vec4<f32>,
}

@fragment
fn fs_main(input: VertexOutput) -> WeightedSources {
    let shaded = shadeFragment(input);
    let coverage = shaded.coverage;
    let source = vec4<f32>(shaded.color.rgb * shaded.color.a, shaded.color.a);

    var term = source;
    var weight = vec4<f32>(0.0);
    switch weightedBlendMode(input) {
        case BLEND_SRC, BLEND_SRC_IN, BLEND_SRC_OUT: {}
        case BLEND_DST: {
            term = vec4<f32>(0.0);
            weight = vec4<f32>(1.0);
        }
        case BLEND_DST_OVER, BLEND_PLUS: {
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
        case BLEND_SRC_ATOP, BLEND_XOR: {
            weight = vec4<f32>(1.0 - source.a);
        }
        case BLEND_MODULATE: {
            term = vec4<f32>(0.0);
            weight = source;
        }
        case BLEND_SCREEN: {
            weight = vec4<f32>(1.0) - source;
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
