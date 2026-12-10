//! Separable Gaussian and Dual Kawase pyramid blur filters with `TileMode`
//! boundary addressing (`Decal`, `Clamp`, `Repeat`, `Mirror`).
//!
//! Small radii (`sigma <= 12.0`), strongly anisotropic kernels, and periodic
//! sub-rect tilings (`Repeat`, `Mirror`) execute the two-pass separable
//! Gaussian shader (`fs_main`). Large isotropic and near-isotropic radii
//! (`sigma > 12.0` with `Decal` or `Clamp`) execute a multi-level Dual Kawase
//! downsample/upsample pyramid (`fs_kawase_down` + `fs_kawase_up`). Every pass
//! writes a target its caller binds: the frame graph for an image filter
//! (ADR-0429), the layer pool for a backdrop.

use crate::pixel_space::AttachmentOrigin;
use std::sync::Arc;

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;
use flui_painting::paint::TileMode;
use smallvec::SmallVec;

pub(crate) use pipeline::BlurPipeline;

use crate::{graph::PassTarget, resources::uniform_pool::UniformPool};

mod generated;
mod pipeline;

use generated::blur;

/// Encode [`TileMode`] into the shader's `u.tile_mode` discriminant.
#[inline]
#[must_use]
pub(crate) const fn encode_tile_mode(tile_mode: TileMode) -> u32 {
    match tile_mode {
        TileMode::Decal => 0,
        TileMode::Clamp => 1,
        TileMode::Repeat => 2,
        TileMode::Mirror => 3,
    }
}

/// Grid alignment (in device pixels) that keeps pyramid downsample texel
/// centers invariant under viewport cropping and integer scene translation.
#[must_use]
pub(crate) fn blur_grid_alignment(sigma_x: f32, sigma_y: f32, tile_mode: TileMode) -> f64 {
    let Some(levels) =
        flui_painting::paint::ImageFilter::desired_kawase_levels(sigma_x, sigma_y, tile_mode)
    else {
        return 2.0;
    };
    f64::from(1_u32 << levels)
}

/// Select pyramid depth `L` (`1..=5`) and variance-matched Kawase tap offsets
/// `[offset_x, offset_y]` for `fb_dim`, or `None` when separable Gaussian is
/// preferred.
#[must_use]
pub(crate) fn kawase_pyramid_plan(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
) -> Option<(u32, [f32; 2])> {
    let desired =
        flui_painting::paint::ImageFilter::desired_kawase_levels(sigma_x, sigma_y, tile_mode)?;
    let (fb_w, fb_h) = fb_dim;
    let mut levels = desired;
    while levels > 0 && ((fb_w >> levels) < 4 || (fb_h >> levels) < 4) {
        levels -= 1;
    }
    if levels == 0 {
        return None;
    }
    let variance_scale = ((1_u32 << (2 * levels)) - 1) as f32 / 3.0;
    let solve_offset = |sigma: f32| -> f32 {
        let raw = ((sigma * sigma / variance_scale) - 1.0).max(0.0) / (25.0 / 12.0);
        raw.sqrt()
    };
    let offset_x = solve_offset(sigma_x);
    let offset_y = solve_offset(sigma_y);
    // Keep tap distance bounded so bilinear fetches never separate into visible ghosts.
    if offset_x > 2.6 || offset_y > 2.6 {
        return None;
    }
    Some((levels, [offset_x.max(0.35), offset_y.max(0.35)]))
}

/// Exact `(texture_fetches, subpasses)` executed by [`apply_blur`] over `fb_dim`,
/// or `None` on arithmetic overflow.
///
/// Dual Kawase executes `levels` 5-tap downsamples and `levels` 8-tap upsamples
/// across `1/4^l` mip targets (`O(pixels)` fetches independent of `sigma`);
/// separable Gaussian executes `(2 * gx + 2 * gy + 2)` fetches per pixel across
/// two full-resolution passes.
#[must_use]
pub(crate) fn blur_sampling_work(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
) -> Option<(usize, usize)> {
    let pixels = (fb_dim.0 as usize).checked_mul(fb_dim.1 as usize)?;
    if let Some((levels, _)) = kawase_pyramid_plan(sigma_x, sigma_y, tile_mode, fb_dim) {
        let mut total = pixels.checked_mul(8)?;
        for lvl in 1..=levels {
            let mw = (fb_dim.0 >> lvl).max(1) as usize;
            let mh = (fb_dim.1 >> lvl).max(1) as usize;
            let mip_pixels = mw.checked_mul(mh)?;
            let taps_per_mip = if lvl < levels { 5 + 8 } else { 5 };
            total = total.checked_add(mip_pixels.checked_mul(taps_per_mip)?)?;
        }
        let subpasses = (levels as usize).checked_mul(2)?;
        Some((total, subpasses))
    } else {
        let gx = crate::record::effects::kernel_radius(sigma_x) as usize;
        let gy = crate::record::effects::kernel_radius(sigma_y) as usize;
        let taps = gx.checked_add(gy)?.checked_mul(2)?.checked_add(2)?;
        Some((pixels.checked_mul(taps)?, 2))
    }
}

/// The size of each texture [`apply_blur`] writes over a source of `fb_dim`,
/// in pass order: the H and V outputs of the separable Gaussian, or the
/// `levels` downsampled mips, the `levels - 1` upsampled ones and the
/// full-size output of the Dual Kawase pyramid.
#[must_use]
pub(crate) fn blur_target_sizes(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
) -> SmallVec<[(u32, u32); 10]> {
    let (fb_w, fb_h) = fb_dim;
    let mip = |shift: u32| ((fb_w >> shift).max(1), (fb_h >> shift).max(1));
    match kawase_pyramid_plan(sigma_x, sigma_y, tile_mode, fb_dim) {
        Some((levels, _)) => (1..=levels)
            .map(mip)
            .chain((0..levels).rev().map(mip))
            .collect::<SmallVec<[(u32, u32); 10]>>(),
        None => SmallVec::from_slice(&[fb_dim, fb_dim]),
    }
}

/// The GPU borrows one blur's passes encode through.
pub(crate) struct BlurEncoder<'a> {
    pub(crate) pipeline: &'a BlurPipeline,
    pub(crate) uniform_pool: &'a mut UniformPool,
    pub(crate) profiler: &'a mut crate::device::pass_profiler::GpuPassProfiler,
    pub(crate) device: &'a Arc<wgpu::Device>,
    pub(crate) encoder: &'a mut crate::frame::encoder::FrameEncoder,
}

/// Blur `source` (Dual Kawase pyramid for large radii, separable H+V
/// Gaussian otherwise) with `tile_mode` boundary semantics into `targets`,
/// one per pass, sized as [`blur_target_sizes`] gives; the last holds the
/// result.
#[expect(
    clippy::too_many_arguments,
    reason = "the blur's sigma, tile mode and geometry are independent inputs beside its targets and GPU borrows"
)]
pub(crate) fn apply_blur(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    source: &wgpu::TextureView,
    content_bounds: Rect<f64>,
    fb_origin: AttachmentOrigin,
    fb_dim: (u32, u32),
    targets: &[PassTarget],
    gpu: BlurEncoder<'_>,
) {
    let (fb_w, fb_h) = fb_dim;
    let AttachmentOrigin {
        x: fb_origin_x,
        y: fb_origin_y,
    } = fb_origin;
    let tile_code = encode_tile_mode(tile_mode);
    let BlurEncoder {
        pipeline,
        uniform_pool,
        profiler,
        device,
        encoder,
    } = gpu;

    let content_rect_uv_h = [
        ((content_bounds.left() - fb_origin_x as f64) / f64::from(fb_w as f32)) as f32,
        ((content_bounds.top() - fb_origin_y as f64) / f64::from(fb_h as f32)) as f32,
        ((content_bounds.right() - fb_origin_x as f64) / f64::from(fb_w as f32)) as f32,
        ((content_bounds.bottom() - fb_origin_y as f64) / f64::from(fb_h as f32)) as f32,
    ];
    let content_rect_uv_v = if tile_mode == TileMode::Decal {
        [0.0_f32, 0.0, 1.0, 1.0]
    } else {
        [0.0_f32, content_rect_uv_h[1], 1.0, content_rect_uv_h[3]]
    };
    let sizes = blur_target_sizes(sigma_x, sigma_y, tile_mode, fb_dim);
    assert_eq!(
        targets.len(),
        sizes.len(),
        "BUG: a blur's caller binds one target per size blur_target_sizes gives"
    );

    let Some((levels, kawase_offset)) = kawase_pyramid_plan(sigma_x, sigma_y, tile_mode, fb_dim)
    else {
        let passes = [
            (sigma_x, 0.0, content_rect_uv_h, source, "Blur H Pass"),
            (
                sigma_y,
                1.0,
                content_rect_uv_v,
                &targets[0].view,
                "Blur V Pass",
            ),
        ];
        for ((sigma, direction, uv_clamp, src_view, label), target) in
            passes.into_iter().zip(targets)
        {
            run_blur_sub_pass(
                blur::BlurUniforms::new(
                    [fb_w as f32, fb_h as f32],
                    sigma,
                    direction,
                    uv_clamp,
                    [0.0, 0.0],
                    tile_code,
                    0,
                ),
                BlurPassTarget {
                    src_view,
                    dst_view: &target.view,
                    ops: target.ops,
                    render_pipeline: &pipeline.pipeline,
                    label,
                },
                pipeline,
                uniform_pool,
                profiler,
                device,
                encoder,
            );
        }
        return;
    };

    let full_uv = [0.0_f32, 0.0, 1.0, 1.0];
    let mut src_view = source;
    let mut src_dim = fb_dim;
    for (index, (target, &size)) in targets.iter().zip(&sizes).enumerate() {
        let is_upsample = index >= levels as usize;
        let (uv_clamp, render_pipeline, label) = if is_upsample {
            (full_uv, &pipeline.kawase_up_pipeline, "Blur Kawase Up")
        } else if index == 0 {
            (
                content_rect_uv_h,
                &pipeline.kawase_down_pipeline,
                "Blur Kawase Down",
            )
        } else {
            (full_uv, &pipeline.kawase_down_pipeline, "Blur Kawase Down")
        };
        run_blur_sub_pass(
            blur::BlurUniforms::new(
                [src_dim.0 as f32, src_dim.1 as f32],
                0.0,
                0.0,
                uv_clamp,
                kawase_offset,
                tile_code,
                0,
            ),
            BlurPassTarget {
                src_view,
                dst_view: &target.view,
                ops: target.ops,
                render_pipeline,
                label,
            },
            pipeline,
            uniform_pool,
            profiler,
            device,
            encoder,
        );
        src_view = &target.view;
        src_dim = size;
    }
}

#[derive(Clone, Copy)]
struct BlurPassTarget<'a> {
    src_view: &'a wgpu::TextureView,
    dst_view: &'a wgpu::TextureView,
    ops: wgpu::Operations<wgpu::Color>,
    render_pipeline: &'a wgpu::RenderPipeline,
    label: &'static str,
}

fn run_blur_sub_pass(
    uniform: blur::BlurUniforms,
    target: BlurPassTarget<'_>,
    pipeline: &BlurPipeline,
    uniform_pool: &mut UniformPool,
    profiler: &mut crate::device::pass_profiler::GpuPassProfiler,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) {
    let BlurPassTarget {
        src_view,
        dst_view,
        ops,
        render_pipeline,
        label: pass_label,
    } = target;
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

    let ts = profiler.pass_writes(pass_label);
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(pass_label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: dst_view,
            resolve_target: None,
            depth_slice: None,
            ops,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: ts,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    pass.set_pipeline(render_pipeline);
    pass.set_bind_group(0, &bind_group, &[]);
    pass.draw(0..6, 0..1);
}
