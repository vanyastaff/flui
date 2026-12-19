// Fragment entry point: one pipeline for every Porter-Duff mode whose blend
// reads no destination alpha, other than SrcOver (ADR-0456 §2).
//
// Requires `wgpu::Features::DUAL_SOURCE_BLENDING` and the `enable
// dual_source_blending;` directive each assembly prepends. The pipeline's
// blend state is `src_factor = One`, `dst_factor = Src1`, `Add`
// (`folded_blend_state`, `pipelines/variants.rs`), so the blender computes
// `src0 + dst * src1`. With the draw's mode giving `S` (the source term at
// full coverage) and `W` (the destination's weight at full coverage), the
// coverage-correct result `mix(dst, S + dst * W, coverage)` is
// `coverage * S + dst * (1 - coverage + coverage * W)`, which the two
// sources below carry. No branch reads a derivative: `shadeFragment` takes
// them before it branches.
//
// The module this is appended to supplies `VertexOutput`, `shadeFragment`
// and `foldedBlendMode`, which reads the draw's mode: a shape's from its
// batch's clip uniform, a gradient's from its instance flags. Each number is
// `blend_mode_number` of its mode (`shaders/blend_mode.rs`).

const BLEND_CLEAR: u32 = 0u;
const BLEND_SRC: u32 = 1u;
const BLEND_DST: u32 = 2u;
const BLEND_DST_IN: u32 = 6u;
const BLEND_DST_OUT: u32 = 8u;
const BLEND_PLUS: u32 = 12u;
const BLEND_MODULATE: u32 = 13u;

struct FoldedSources {
    /// The source term, scaled by coverage.
    @location(0) @blend_src(0) color: vec4<f32>,
    /// The fraction of the destination that survives.
    @location(0) @blend_src(1) destination_weight: vec4<f32>,
}

@fragment
fn fs_main(input: VertexOutput) -> FoldedSources {
    let shaded = shadeFragment(input);
    let coverage = shaded.coverage;
    let source = vec4<f32>(shaded.color.rgb * shaded.color.a, shaded.color.a);

    var term = vec4<f32>(0.0);
    var weight = vec4<f32>(0.0);
    switch foldedBlendMode(input) {
        case BLEND_SRC: {
            term = source;
        }
        case BLEND_DST: {
            weight = vec4<f32>(1.0);
        }
        case BLEND_DST_IN: {
            weight = vec4<f32>(source.a);
        }
        case BLEND_DST_OUT: {
            weight = vec4<f32>(1.0 - source.a);
        }
        case BLEND_PLUS: {
            term = source;
            weight = vec4<f32>(1.0);
        }
        case BLEND_MODULATE: {
            weight = source;
        }
        // Nothing of the source, and the destination kept outside the
        // coverage; a number no folded mode has draws as `Clear` too.
        case BLEND_CLEAR, default: {}
    }

    var sources: FoldedSources;
    sources.color = coverage * term;
    sources.destination_weight = vec4<f32>(1.0 - coverage) + coverage * weight;
    return sources;
}
