//! Separable Gaussian blur filter: two sub-passes (H then V) over a
//! premultiplied RGBA offscreen.
//!
//! The only public entry point is `apply_blur`, called by
//! `apply_image_filter_passes` when an `ImageFilterPass::Blur` is in the
//! pass chain.
//!
//! ## Two-sub-pass design
//!
//! A separable Gaussian blur is O(N) per pixel rather than O(N²):
//!
//! 1. **H pass** (`direction = 0`): read `source_tex`, write `h_tex` — horizontal scan.
//! 2. **V pass** (`direction = 1`): read `h_tex`,     write `v_tex` — vertical scan.
//!
//! At most **two** pooled textures are live simultaneously (source is
//! caller-owned, `h_tex` lives only between the two sub-passes and is dropped
//! before returning).
//!
//! ## Premultiplied-direct invariant
//!
//! The Gaussian kernel operates directly on premultiplied RGBA in
//! sRGB-encoded space — NO unpremultiply step, NO sRGB→linear conversion.
//! This matches Impeller `gaussian_blur_filter_contents.cc:935`
//! (`apply_unpremultiply=false`).  The CPU oracle in `blur_filter_tests.rs`
//! follows the same contract.
//!
//! ## √3·sigma kernel extent
//!
//! The kernel half-radius is `kernel_radius(sigma) = ceil(sigma × √3)`, matching
//! Impeller's `kKernelRadiusPerSigma = √3` (`sigma.h:24`).  Running-sum
//! renormalisation in the shader compensates for the truncated tails.
//!
//! ## Decal semantics
//!
//! wgpu has no `AddressMode::Decal`.  The H pass decals in-shader:
//! samples outside `content_bounds` return `vec4(0.0)`.  The V pass decals
//! at the texture edge `[0,1]` so it reads the full H-pass halo — identical
//! to the morphology filter's V-pass strategy.
//!
//! ## Anisotropic
//!
//! `sigma_x` drives the H pass, `sigma_y` drives the V pass.  The passes
//! are independent, producing a true anisotropic Gaussian blur.

use std::sync::Arc;

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;

pub(crate) use pipeline::BlurPipeline;

use crate::{
    resources::GpuResources, resources::texture_pool::PooledTexture,
    resources::uniform_pool::UniformPool,
};

mod generated;
mod pipeline;

use generated::blur;

/// Apply a Gaussian blur to `source_tex` via two separable sub-passes
/// (H then V), returning the filtered texture.
///
/// ## Premultiplied-direct
///
/// The Gaussian kernel operates on premultiplied sRGB-encoded RGBA — no
/// unpremultiply step, no linearisation.  Matching Impeller.
///
/// ## Parameters
///
/// - `sigma_x` — Gaussian sigma for the horizontal pass.
/// - `sigma_y` — Gaussian sigma for the vertical pass.
/// - `source_tex` — premultiplied RGBA offscreen from `render_filter_input`.
/// - `content_bounds` — AABB of the content in **full-frame** physical pixels; rebased
///   to fb-local UV by subtracting `fb_origin` before dividing by `fb_dim`.
/// - `fb_origin` — integer-aligned top-left of the offscreen frame in device pixels
///   (computed in `painter::layer`). Used to rebase `content_bounds` to fb-local UV
///   (`content_rect_uv = (content_bounds - fb_origin) / fb_dim`).
/// - `fb_dim` — integer dimensions `(width, height)` of the source texture and all
///   intermediate textures acquired here. The blur shader's `texture_size` uniform
///   MUST be `fb_dim`, not `viewport_size` (the denominator is integer fb_dim,
///   avoiding the SSAA-tile-denominator bug class).
/// - `surface_format` — texture format of the render target.
/// - `pipeline` — the blur pipeline (render pipeline + generated bind-group helpers).
/// - `resources` — mutable GPU resource manager (texture pool).
/// - `device` — wgpu device for buffer and bind-group creation.
/// - `encoder` — command encoder that both sub-passes are recorded into.
///
/// ## Pool discipline (≤ 2 live textures)
///
/// - `h_tex` is acquired before the H pass and dropped immediately after the V
///   pass starts reading it, so only `h_tex` + `v_tex` are simultaneously live.
/// - `source_tex` is a caller-owned borrow — not counted against this limit.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU pass functions require device/encoder/pipeline/resources plus the operation inputs"
)]
pub(crate) fn apply_blur(
    sigma_x: f32,
    sigma_y: f32,
    source_tex: &PooledTexture,
    content_bounds: Rect<f64>,
    fb_origin: (i64, i64),
    fb_dim: (u32, u32),
    surface_format: wgpu::TextureFormat,
    pipeline: &BlurPipeline,
    resources: &mut GpuResources,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) -> PooledTexture {
    let (fb_w, fb_h) = fb_dim;
    let (fb_origin_x, fb_origin_y) = fb_origin;

    // Rebase the content AABB to fb-local UV coordinates.
    //
    // The source texture is fb_dim-sized, with pixel (0,0) = fb_origin in device
    // space. The H-pass decal guard compares sample UV against content_rect_uv;
    // without subtracting fb_origin the guard is in viewport UV space, which is
    // correct for a full-viewport source but WRONG for a fb_dim-sized source —
    // every content UV would be shifted by fb_origin/viewport, landing outside [0,1]
    // for off-origin content and clipping the blur decal to the wrong region.
    let content_rect_uv_h = [
        (content_bounds.left() - fb_origin_x as f64) / f64::from(fb_w as f32),
        (content_bounds.top() - fb_origin_y as f64) / f64::from(fb_h as f32),
        (content_bounds.right() - fb_origin_x as f64) / f64::from(fb_w as f32),
        (content_bounds.bottom() - fb_origin_y as f64) / f64::from(fb_h as f32),
    ];
    // The V pass reads the H-pass output whose content extent has already grown
    // horizontally into the halo. Decaling the V pass at the original content
    // rect would clip that halo and drop diagonal/corner blur, so the V pass
    // decals only at the texture edge ([0,1]) — the H output is already
    // transparent outside its (grown) content.  Matches the morphology V-pass
    // strategy and Impeller's grown-target-per-pass decal.
    let content_rect_uv_v = [0.0_f32, 0.0, 1.0, 1.0];

    // Impeller-style mip-downsampled Gaussian blur for large sigmas:
    // At σ >= 10 (2×) or σ >= 20 (4×) on evenly divisible dimensions,
    // downsampling with hardware bilinear filtering before running H+V passes
    // reduces fragment count by 4×–16× and kernel taps by 2×–4× while keeping
    // full-vs-partial damage phase error below 1/255.
    let scale: u32 = if sigma_x >= 20.0
        && sigma_y >= 20.0
        && fb_w >= 128
        && fb_h >= 128
        && fb_w.is_multiple_of(4)
        && fb_h.is_multiple_of(4)
    {
        4
    } else if sigma_x >= 10.0
        && sigma_y >= 10.0
        && fb_w >= 64
        && fb_h >= 64
        && fb_w.is_multiple_of(2)
        && fb_h.is_multiple_of(2)
    {
        2
    } else {
        1
    };

    if scale > 1 {
        let half_w = (fb_w / 2).max(1);
        let half_h = (fb_h / 2).max(1);
        let down1 = resources
            .layer_texture_pool_mut()
            .acquire(half_w, half_h, surface_format);
        run_blur_sub_pass(
            blur::BlurUniforms::new(
                [half_w as f32, half_h as f32],
                0.0,
                0.0,
                content_rect_uv_h.map(|v| v as f32),
            ),
            source_tex.view(),
            down1.view(),
            pipeline,
            resources.uniform_pool_mut(),
            device,
            encoder,
            "Blur Downsample 2x",
        );

        let (work_tex, work_w, work_h) = if scale == 4 {
            let q_w = (half_w / 2).max(1);
            let q_h = (half_h / 2).max(1);
            let down2 = resources
                .layer_texture_pool_mut()
                .acquire(q_w, q_h, surface_format);
            run_blur_sub_pass(
                blur::BlurUniforms::new([q_w as f32, q_h as f32], 0.0, 0.0, content_rect_uv_v),
                down1.view(),
                down2.view(),
                pipeline,
                resources.uniform_pool_mut(),
                device,
                encoder,
                "Blur Downsample 4x",
            );
            drop(down1);
            (down2, q_w, q_h)
        } else {
            (down1, half_w, half_h)
        };

        let scale_f = scale as f32;
        let h_tex = resources
            .layer_texture_pool_mut()
            .acquire(work_w, work_h, surface_format);
        run_blur_sub_pass(
            blur::BlurUniforms::new(
                [work_w as f32, work_h as f32],
                sigma_x / scale_f,
                0.0,
                content_rect_uv_v,
            ),
            work_tex.view(),
            h_tex.view(),
            pipeline,
            resources.uniform_pool_mut(),
            device,
            encoder,
            "Blur H Pass (Downsampled)",
        );
        drop(work_tex);

        let v_tex = resources
            .layer_texture_pool_mut()
            .acquire(work_w, work_h, surface_format);
        run_blur_sub_pass(
            blur::BlurUniforms::new(
                [work_w as f32, work_h as f32],
                sigma_y / scale_f,
                1.0,
                content_rect_uv_v,
            ),
            h_tex.view(),
            v_tex.view(),
            pipeline,
            resources.uniform_pool_mut(),
            device,
            encoder,
            "Blur V Pass (Downsampled)",
        );
        drop(h_tex);

        let out_tex = resources
            .layer_texture_pool_mut()
            .acquire(fb_w, fb_h, surface_format);
        run_blur_sub_pass(
            blur::BlurUniforms::new([fb_w as f32, fb_h as f32], 0.0, 0.0, content_rect_uv_v),
            v_tex.view(),
            out_tex.view(),
            pipeline,
            resources.uniform_pool_mut(),
            device,
            encoder,
            "Blur Upsample Pass",
        );
        drop(v_tex);
        return out_tex;
    }

    // ── H pass: source_tex → h_tex ──────────────────────────────────────────
    //
    // texture_size = fb_dim, NOT viewport_size:
    // The blur shader divides sample offsets by texture_size to get UV steps.
    // Using the full viewport size for a fb_dim-sized texture scales the kernel
    // offsets down by (fb/vp), effectively widening the blur to (sigma * vp/fb)
    // texels — incorrect. The shader must see the actual texture dimensions.
    let h_tex = resources
        .layer_texture_pool_mut()
        .acquire(fb_w, fb_h, surface_format);
    run_blur_sub_pass(
        blur::BlurUniforms::new(
            [fb_w as f32, fb_h as f32],
            sigma_x,
            0.0, // horizontal
            (content_rect_uv_h).map(|v| v as f32),
        ),
        source_tex.view(),
        h_tex.view(),
        pipeline,
        resources.uniform_pool_mut(),
        device,
        encoder,
        "Blur H Pass",
    );

    // ── V pass: h_tex → v_tex ───────────────────────────────────────────────
    let v_tex = resources
        .layer_texture_pool_mut()
        .acquire(fb_w, fb_h, surface_format);
    run_blur_sub_pass(
        blur::BlurUniforms::new(
            [fb_w as f32, fb_h as f32],
            sigma_y,
            1.0, // vertical
            content_rect_uv_v,
        ),
        h_tex.view(),
        v_tex.view(),
        pipeline,
        resources.uniform_pool_mut(),
        device,
        encoder,
        "Blur V Pass",
    );
    // `h_tex` drops here, returning to the pool.  Only `v_tex` remains live.
    drop(h_tex);

    v_tex
}

// ── Sub-pass helper ───────────────────────────────────────────────────────────

/// Record one H or V Gaussian blur render pass into `encoder`.
///
/// Writes into `dst_view` using `LoadOp::Clear(TRANSPARENT)` so pixels outside
/// the viewport are transparent (R3 invariant). `REPLACE` blend prevents the
/// GPU from re-blending the premultiplied output.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU sub-pass needs the uniform, src/dst views, pipeline, pool, device, encoder, and label"
)]
fn run_blur_sub_pass(
    uniform: blur::BlurUniforms,
    src_view: &wgpu::TextureView,
    dst_view: &wgpu::TextureView,
    pipeline: &BlurPipeline,
    uniform_pool: &mut UniformPool,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
    pass_label: &str,
) {
    // Uniform (32 bytes) written into a frame-distinct buffer from the reusable
    // pool — no per-pass allocation; each pass still binds its own buffer.
    let uniform_buffer = uniform_pool.alloc(cast_slice(&[uniform]));

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(pass_label),
        layout: &pipeline.bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: uniform_buffer,
                    offset: 0,
                    size: None,
                }),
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
                view: dst_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    // R3: clear to TRANSPARENT so pixels outside the content
                    // area are transparent — matching the offscreen invariant.
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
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
