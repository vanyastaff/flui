//! Separable morphological filter: dilate (per-channel max) or erode (per-channel min).
//!
//! The only entry point is `apply_morphology`, which `replay::filter_chain::apply`
//! calls for an `ImageFilterPass::Morph` step of a layer filter's chain or a
//! backdrop's. Its radius is per axis: the H pass takes `radius[0]`, the V
//! pass `radius[1]`.
//!
//! ## Two-sub-pass design
//!
//! A separable morphological filter is O(N) per pixel rather than O(N²):
//!
//! 1. **H pass** (`direction = 0`): read the source, write the first target (horizontal scan).
//! 2. **V pass** (`direction = 1`): read the first target, write the second (vertical scan).
//!
//! The two sub-passes write the targets the caller binds; the frame graph
//! aliases the first with every texture whose life it does not overlap.
//!
//! ## Premultiplied-direct invariant
//!
//! max/min operates directly on premultiplied RGBA — NO unpremultiply step.
//! The CPU oracle in `src/tests/morphology_filter.rs` follows the same contract.
//!
//! ## Decal semantics
//!
//! wgpu has no `AddressMode::Decal`. The shader implements decal in-shader:
//! samples outside `content_bounds_uv` return transparent black (`vec4(0)`) for
//! both dilate and erode rather than clamping the UV, while `erode` initializes
//! its accumulator to `vec4(65504, 65504, 65504, 1)` so HDR `Rgba16Float`
//! channels above `1.0` survive `min`.

use crate::pixel_space::AttachmentOrigin;

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;
use flui_painting::paint::MAX_MORPHOLOGY_RADIUS;

pub(crate) use pipeline::MorphologyPipeline;

use crate::{
    filters::pass::{SingleSourceFilterPass, encode_single_source_filter},
    graph::PassTarget,
    record::command_ir::MorphOp,
    resources::uniform_pool::UniformPool,
};

mod generated;
mod pipeline;

use generated::morphology;

/// Apply a morphological filter (dilate or erode) to `source` via two
/// separable sub-passes (H then V) into `targets`; the second holds the
/// result.
///
/// - `radius`: kernel half-radius in physical pixels, across then down, each
///   cut at [`MAX_MORPHOLOGY_RADIUS`]; the H pass samples
///   `[-ceil(radius[0]) ..= ceil(radius[0])]` texels and the V pass
///   `[-ceil(radius[1]) ..= ceil(radius[1])]`.
/// - `content_bounds` — the AABB of the actual content in **full-frame** physical pixels;
///   rebased to fb-local UV by subtracting `fb_origin` before dividing by `fb_dim`.
/// - `fb_dim`: integer dimensions `(width, height)` of the source texture and both
///   targets. The shader's `texture_size` uniform is set to `fb_dim`.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU pass functions require device/encoder/pipeline/resources plus the operation inputs"
)]
pub(crate) fn apply_morphology(
    radius: [f32; 2],
    morph_op: MorphOp,
    source: &wgpu::TextureView,
    content_bounds: Rect<f64>,
    fb_origin: AttachmentOrigin,
    fb_dim: (u32, u32),
    pipeline: &MorphologyPipeline,
    targets: [&PassTarget; 2],
    uniform_pool: &mut UniformPool,
    device: &wgpu::Device,
    encoder: &mut crate::device::encoder::FrameEncoder,
) {
    let (fb_w, fb_h) = fb_dim;
    let AttachmentOrigin {
        x: fb_origin_x,
        y: fb_origin_y,
    } = fb_origin;

    // Rebase the content AABB to fb-local UV coordinates.
    //
    // The source texture is fb_dim-sized with pixel (0,0) = fb_origin in device space.
    // The H-pass decal guard compares sample UV against content_rect_uv; without
    // subtracting fb_origin the UV is in viewport space, which would be wrong for an
    // off-origin grown-bounds texture (content UV would not fall in [0, fb_dim]).
    let content_rect_uv_h = [
        (content_bounds.left() - fb_origin_x as f64) / f64::from(fb_w as f32),
        (content_bounds.top() - fb_origin_y as f64) / f64::from(fb_h as f32),
        (content_bounds.right() - fb_origin_x as f64) / f64::from(fb_w as f32),
        (content_bounds.bottom() - fb_origin_y as f64) / f64::from(fb_h as f32),
    ];
    // The V pass reads the H-pass OUTPUT, whose content extent has already grown
    // (dilate) horizontally beyond `content_bounds` into the halo. Decaling the V
    // pass at the original content rect would clip that halo and drop diagonal /
    // corner growth, so the V pass decals only at the texture edge ([0,1]) — the
    // H output is already transparent outside its (grown) content.
    let content_rect_uv_v = [0.0_f32, 0.0, 1.0, 1.0];

    // Operation selector: 0.0 = dilate, 1.0 = erode.
    let op_selector = match morph_op {
        MorphOp::Dilate => 0.0_f32,
        MorphOp::Erode => 1.0_f32,
    };

    // The plan of the filter's input and its damage read the same limit
    // (`ImageFilterPass::support_radius`, `flui-layer`'s closure).
    #[expect(
        clippy::cast_possible_truncation,
        reason = "MAX_MORPHOLOGY_RADIUS is a small whole number"
    )]
    let radius = radius.map(|radius| radius.clamp(0.0, MAX_MORPHOLOGY_RADIUS as f32));
    let [h_target, v_target] = targets;
    let passes = [
        (
            0.0,
            radius[0],
            content_rect_uv_h.map(|v| v as f32),
            source,
            h_target,
            "Morphology H Pass",
        ),
        (
            1.0,
            radius[1],
            content_rect_uv_v,
            &h_target.view,
            v_target,
            "Morphology V Pass",
        ),
    ];
    for (direction, radius, content_rect_uv, src_view, dst, label) in passes {
        let uniform = morphology::MorphUniforms::new(
            [fb_w as f32, fb_h as f32],
            radius,
            direction,
            content_rect_uv,
            op_selector,
        );
        encode_single_source_filter(
            SingleSourceFilterPass {
                label,
                pipeline: &pipeline.pipeline,
                bind_group_layout: &pipeline.bind_group_layout,
                sampler: &pipeline.sampler,
                uniform_bytes: cast_slice(&[uniform]),
                source: src_view,
                target: dst,
                timestamp_writes: None,
            },
            uniform_pool,
            device,
            encoder,
        );
    }
}
