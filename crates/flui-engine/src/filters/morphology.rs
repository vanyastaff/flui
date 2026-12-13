//! Separable morphological filter: dilate (per-channel max) or erode (per-channel min).
//!
//! The only public entry point is `apply_morphology`, called by
//! `apply_image_filter_passes` when an `ImageFilterPass::Morph` is in the
//! pass chain.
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
use std::sync::Arc;

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;

pub(crate) use pipeline::MorphologyPipeline;

use crate::{graph::PassTarget, record::command_ir::MorphOp, resources::uniform_pool::UniformPool};

mod generated;
mod pipeline;

use generated::morphology;

/// Apply a morphological filter (dilate or erode) to `source` via two
/// separable sub-passes (H then V) into `targets`; the second holds the
/// result.
///
/// - `radius` — kernel half-radius in physical pixels; the shader samples
///   `[-ceil(radius) ..= ceil(radius)]` texels in each direction.
/// - `content_bounds` — the AABB of the actual content in **full-frame** physical pixels;
///   rebased to fb-local UV by subtracting `fb_origin` before dividing by `fb_dim`.
/// - `fb_dim`: integer dimensions `(width, height)` of the source texture and both
///   targets. The shader's `texture_size` uniform is set to `fb_dim`.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU pass functions require device/encoder/pipeline/resources plus the operation inputs"
)]
pub(crate) fn apply_morphology(
    radius: f32,
    morph_op: MorphOp,
    source: &wgpu::TextureView,
    content_bounds: Rect<f64>,
    fb_origin: AttachmentOrigin,
    fb_dim: (u32, u32),
    pipeline: &MorphologyPipeline,
    targets: [&PassTarget; 2],
    uniform_pool: &mut UniformPool,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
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

    // ── H pass: source → targets[0] ─────────────────────────────────────────
    //
    // texture_size = fb_dim: the shader uses texture_size to
    // convert kernel offsets to UV deltas. Using viewport_size for a smaller
    // fb_dim texture over-shrinks the UV step → effectively widens the kernel.
    let [h_target, v_target] = targets;
    run_morph_sub_pass(
        morphology::MorphUniforms::new(
            [fb_w as f32, fb_h as f32],
            radius,
            0.0, // horizontal
            (content_rect_uv_h).map(|v| v as f32),
            op_selector,
        ),
        source,
        h_target,
        pipeline,
        uniform_pool,
        device,
        encoder,
        "Morphology H Pass",
    );

    // ── V pass: targets[0] → targets[1] ─────────────────────────────────────
    run_morph_sub_pass(
        morphology::MorphUniforms::new(
            [fb_w as f32, fb_h as f32],
            radius,
            1.0, // vertical
            content_rect_uv_v,
            op_selector,
        ),
        &h_target.view,
        v_target,
        pipeline,
        uniform_pool,
        device,
        encoder,
        "Morphology V Pass",
    );
}

// ── Sub-pass helper ───────────────────────────────────────────────────────────

/// Record one H or V morphology render pass into `encoder`.
///
/// Writes into `dst_view` using `LoadOp::Clear(TRANSPARENT)` so pixels outside
/// the viewport are transparent (R3 invariant). `REPLACE` blend prevents the
/// GPU from re-blending the premultiplied output.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU sub-pass needs the uniform, src/dst views, pipeline, pool, device, encoder, and label"
)]
fn run_morph_sub_pass(
    uniform: morphology::MorphUniforms,
    src_view: &wgpu::TextureView,
    dst: &PassTarget,
    pipeline: &MorphologyPipeline,
    uniform_pool: &mut UniformPool,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
    pass_label: &str,
) {
    // Uniform (48 bytes) written into a frame-distinct buffer from the reusable
    // pool — no per-pass allocation; each pass still binds its own buffer.
    let uniform_slice = uniform_pool.alloc(cast_slice(&[uniform]));

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(pass_label),
        layout: &pipeline.bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_slice.as_binding_resource(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(src_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
            },
        ],
    });

    {
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(pass_label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &dst.view,
                resolve_target: None,
                depth_slice: None,
                // The graph gives a first write `Clear(TRANSPARENT)`, so pixels
                // outside the content area read transparent (R3).
                ops: dst.ops,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &bind_group, &[]);
        // 6 vertices synthesised in the VS — no vertex buffer.
        render_pass.draw(0..6, 0..1);
    }
}
