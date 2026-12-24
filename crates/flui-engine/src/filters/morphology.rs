//! Separable morphological filter: dilate (per-channel max) or erode (per-channel min).
//!
//! The only entry point is `apply_morphology`, which `replay::filter_chain::apply`
//! calls for an `ImageFilterPass::Morph` step of a layer filter's chain or a
//! backdrop's.
//!
//! ## Passes
//!
//! [`MorphPlan`] gives the passes: across the picture, then down it, each axis in
//! as many as its radius asks for, with a few samples a pass. Each writes the
//! target the caller binds for it; the frame graph aliases each with every
//! texture whose life it does not overlap.
//!
//! ## Premultiplied-direct invariant
//!
//! max/min operates directly on premultiplied RGBA: there is no unpremultiply
//! step. The CPU oracle in `src/tests/morphology_filter.rs` follows the same
//! contract.
//!
//! ## Decal semantics
//!
//! wgpu has no `AddressMode::Decal`. The shader implements decal in-shader:
//! samples outside `content_rect_uv` are transparent black (`vec4(0)`) for
//! both dilate and erode rather than clamping the UV, while `erode` initializes
//! its accumulator to `vec4(65504, 65504, 65504, 1)` so HDR `Rgba16Float`
//! channels above `1.0` survive `min`.

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;

pub(crate) use pipeline::MorphologyPipeline;

use crate::{
    filters::pass::{SingleSourceFilterPass, encode_single_source_filter},
    graph::PassTarget,
    record::{
        command_ir::{FilterFrame, MorphOp},
        morph_plan::MorphPlan,
    },
    resources::uniform_pool::UniformPool,
};

mod generated;
mod pipeline;

use generated::morphology;

/// Dilates or erodes `source` by the passes of `plan` into `targets`, one a
/// pass in its order; the last holds the result.
///
/// - `content_bounds`: the bounds of what `source` holds, in root pixels.
/// - `frame`: where `source` and every target lie, all of one size.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU pass functions require device/encoder/pipeline/resources plus the operation inputs"
)]
pub(crate) fn apply_morphology(
    plan: &MorphPlan,
    morph_op: MorphOp,
    source: &wgpu::TextureView,
    content_bounds: Rect<f64>,
    frame: FilterFrame,
    pipeline: &MorphologyPipeline,
    targets: &[PassTarget],
    uniform_pool: &mut UniformPool,
    device: &wgpu::Device,
    encoder: &mut crate::device::encoder::FrameEncoder,
) {
    assert_eq!(
        targets.len(),
        plan.passes().len(),
        "BUG: a morphology's caller binds one target per pass of its plan"
    );
    let (width, height) = frame.dim;
    // The first pass reads the content alone, in the frame's own UV space.
    let content = [
        (content_bounds.left() - frame.origin.x as f64) / f64::from(width),
        (content_bounds.top() - frame.origin.y as f64) / f64::from(height),
        (content_bounds.right() - frame.origin.x as f64) / f64::from(width),
        (content_bounds.bottom() - frame.origin.y as f64) / f64::from(height),
    ]
    .map(|edge| edge as f32);
    // The passes after it read what the pass before wrote, whose texel holds
    // the extreme of a window. A window around a place past the frame's edge
    // still reaches into the frame: a dilation takes the frame's nearest texel
    // for it, whose window holds all of that part and nothing outside the whole
    // kernel. An erosion of a window that leaves the frame is transparent.
    let written = match morph_op {
        MorphOp::Dilate => [f32::MIN, f32::MIN, f32::MAX, f32::MAX],
        MorphOp::Erode => [0.0, 0.0, 1.0, 1.0],
    };
    let op_selector = match morph_op {
        MorphOp::Dilate => 0.0_f32,
        MorphOp::Erode => 1.0_f32,
    };

    let mut read = source;
    for (index, (pass, target)) in plan.passes().iter().zip(targets).enumerate() {
        let uniform = morphology::MorphUniforms::new(
            [width as f32, height as f32],
            if pass.down { 1.0 } else { 0.0 },
            op_selector,
            if index == 0 { content } else { written },
            [
                pass.first,
                pass.apart,
                pass.last,
                pass.samples.cast_signed(),
            ],
        );
        encode_single_source_filter(
            SingleSourceFilterPass {
                label: if pass.down {
                    "Morphology Down"
                } else {
                    "Morphology Across"
                },
                pipeline: &pipeline.pipeline,
                bind_group_layout: &pipeline.bind_group_layout,
                sampler: &pipeline.sampler,
                uniform_bytes: cast_slice(&[uniform]),
                source: read,
                target,
            },
            uniform_pool,
            device,
            encoder,
        );
        read = &target.view;
    }
}
