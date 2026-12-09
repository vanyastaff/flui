//! Separable Gaussian and Dual Kawase pyramid blur filters with `TileMode`
//! boundary addressing (`Decal`, `Clamp`, `Repeat`, `Mirror`).
//!
//! Small radii (`sigma <= 12.0`), strongly anisotropic kernels, and periodic
//! sub-rect tilings (`Repeat`, `Mirror`) execute the two-pass separable
//! Gaussian shader (`fs_main`). Large isotropic and near-isotropic radii
//! (`sigma > 12.0` with `Decal` or `Clamp`) execute a multi-level Dual Kawase
//! downsample/upsample pyramid (`fs_kawase_down` + `fs_kawase_up`) scheduled
//! through [`crate::graph::RenderGraph`].

use crate::pixel_space::AttachmentOrigin;
use std::sync::Arc;

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;
use flui_painting::paint::TileMode;

pub(crate) use pipeline::BlurPipeline;

use crate::{
    graph::{PassKind, TransientTextureDesc},
    resources::GpuResources,
    resources::texture_pool::PooledTexture,
    resources::uniform_pool::UniformPool,
};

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

/// Apply a blur to `source_tex` (Dual Kawase pyramid for large radii, separable
/// H+V Gaussian otherwise) with `tile_mode` boundary semantics.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU pass functions require device/encoder/pipeline/resources plus the operation inputs"
)]
pub(crate) fn apply_blur(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    source_tex: &PooledTexture,
    content_bounds: Rect<f64>,
    fb_origin: AttachmentOrigin,
    fb_dim: (u32, u32),
    surface_format: wgpu::TextureFormat,
    pipeline: &BlurPipeline,
    resources: &mut GpuResources,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) -> PooledTexture {
    let (fb_w, fb_h) = fb_dim;
    let AttachmentOrigin {
        x: fb_origin_x,
        y: fb_origin_y,
    } = fb_origin;
    let tile_code = encode_tile_mode(tile_mode);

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

    if let Some((levels, kawase_offset)) = kawase_pyramid_plan(sigma_x, sigma_y, tile_mode, fb_dim)
    {
        return apply_dual_kawase_pyramid(
            KawasePyramidSpec {
                levels,
                offset: kawase_offset,
                tile_code,
                content_rect_uv_0: content_rect_uv_h,
                fb_dim,
                surface_format,
            },
            source_tex,
            pipeline,
            resources,
            device,
            encoder,
        );
    }

    // Build, compile, materialize aliased transients, and execute the 2-pass Gaussian DAG.
    let v_tex = resources
        .layer_texture_pool_mut()
        .acquire(fb_w, fb_h, surface_format);
    let (graph, transients, pool, uniform_pool, profiler) = resources.filter_execution_parts_mut();
    graph.reset();
    let src_handle = graph.import_texture("Blur Source", false);
    let h_handle = graph.create_transient(
        "Blur H Intermediate",
        TransientTextureDesc {
            width: fb_w,
            height: fb_h,
            format: surface_format,
            sample_count: 1,
        },
    );
    let v_handle = graph.import_texture("Blur V Output", true);
    let h_pass_id = graph.add_pass("Blur H Pass", PassKind::Filter, |b| {
        b.read(src_handle)
            .write_color(h_handle, Some(wgpu::Color::TRANSPARENT));
    });
    let _v_pass_id = graph.add_pass("Blur V Pass", PassKind::Filter, |b| {
        b.read(h_handle)
            .write_color(v_handle, Some(wgpu::Color::TRANSPARENT));
    });
    let _ = graph
        .compile()
        .expect("BUG: 2-pass Gaussian blur RenderGraph must be acyclic");
    let (tex_nodes, schedule) = graph.textures_and_schedule();
    transients.materialize(tex_nodes, schedule, pool);

    for compiled_pass in &schedule.passes {
        let att = &compiled_pass.color_attachments[0];
        let (uniform, src_view, dst_view) = if compiled_pass.id == h_pass_id {
            let dst = transients
                .get(h_handle)
                .expect("BUG: materialized Blur H transient slot must resolve")
                .view();
            (
                blur::BlurUniforms::new(
                    [fb_w as f32, fb_h as f32],
                    sigma_x,
                    0.0,
                    content_rect_uv_h,
                    [0.0, 0.0],
                    tile_code,
                    0,
                ),
                source_tex.view(),
                dst,
            )
        } else {
            let src = transients
                .get(h_handle)
                .expect("BUG: materialized Blur H transient slot must resolve")
                .view();
            (
                blur::BlurUniforms::new(
                    [fb_w as f32, fb_h as f32],
                    sigma_y,
                    1.0,
                    content_rect_uv_v,
                    [0.0, 0.0],
                    tile_code,
                    0,
                ),
                src,
                v_tex.view(),
            )
        };
        run_blur_sub_pass(
            uniform,
            BlurPassTarget {
                src_view,
                dst_view,
                ops: wgpu::Operations {
                    load: att.load,
                    store: att.store,
                },
                render_pipeline: &pipeline.pipeline,
                label: compiled_pass.label,
            },
            pipeline,
            uniform_pool,
            profiler,
            device,
            encoder,
        );
    }
    transients.release(pool);

    v_tex
}

#[derive(Clone, Copy)]
struct KawasePyramidSpec {
    levels: u32,
    offset: [f32; 2],
    tile_code: u32,
    content_rect_uv_0: [f32; 4],
    fb_dim: (u32, u32),
    surface_format: wgpu::TextureFormat,
}

fn apply_dual_kawase_pyramid(
    spec: KawasePyramidSpec,
    source_tex: &PooledTexture,
    pipeline: &BlurPipeline,
    resources: &mut GpuResources,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) -> PooledTexture {
    let KawasePyramidSpec {
        levels,
        offset: kawase_offset,
        tile_code,
        content_rect_uv_0,
        fb_dim,
        surface_format,
    } = spec;
    struct KawaseStageSpec {
        pass_id: crate::graph::PassId,
        src_tex: crate::graph::TextureHandle,
        dst_tex: crate::graph::TextureHandle,
        src_dim: (u32, u32),
        uv_clamp: [f32; 4],
        is_upsample: bool,
    }

    let (fb_w, fb_h) = fb_dim;
    let out_tex = resources
        .layer_texture_pool_mut()
        .acquire(fb_w, fb_h, surface_format);
    let (graph, transients, pool, uniform_pool, profiler) = resources.filter_execution_parts_mut();

    graph.reset();
    let src_handle = graph.import_texture("Kawase Source", false);
    let out_handle = graph.import_texture("Kawase Final Output", true);
    let full_uv = [0.0_f32, 0.0, 1.0, 1.0];

    let mut mip_dims: [(u32, u32); 5] = [(1, 1); 5];
    let mut stages: smallvec::SmallVec<[KawaseStageSpec; 10]> = smallvec::SmallVec::new();
    let mut prev_handle = src_handle;
    let mut prev_dim = (fb_w, fb_h);

    for (level, slot) in mip_dims.iter_mut().enumerate().take(levels as usize) {
        let shift = (level + 1) as u32;
        let mip_w = (fb_w >> shift).max(1);
        let mip_h = (fb_h >> shift).max(1);
        *slot = (mip_w, mip_h);
        let next_handle = graph.create_transient(
            "Kawase Down Mip",
            TransientTextureDesc {
                width: mip_w,
                height: mip_h,
                format: surface_format,
                sample_count: 1,
            },
        );
        let pass_id = graph.add_pass("Blur Kawase Down", PassKind::Filter, |b| {
            b.read(prev_handle)
                .write_color(next_handle, Some(wgpu::Color::TRANSPARENT));
        });
        stages.push(KawaseStageSpec {
            pass_id,
            src_tex: prev_handle,
            dst_tex: next_handle,
            src_dim: prev_dim,
            uv_clamp: if level == 0 {
                content_rect_uv_0
            } else {
                full_uv
            },
            is_upsample: false,
        });
        prev_handle = next_handle;
        prev_dim = (mip_w, mip_h);
    }

    for level in (0..(levels as usize)).rev() {
        let (dst_w, dst_h) = if level == 0 {
            (fb_w, fb_h)
        } else {
            mip_dims[level - 1]
        };
        let next_handle = if level == 0 {
            out_handle
        } else {
            graph.create_transient(
                "Kawase Up Mip",
                TransientTextureDesc {
                    width: dst_w,
                    height: dst_h,
                    format: surface_format,
                    sample_count: 1,
                },
            )
        };
        let pass_id = graph.add_pass("Blur Kawase Up", PassKind::Filter, |b| {
            b.read(prev_handle)
                .write_color(next_handle, Some(wgpu::Color::TRANSPARENT));
        });
        stages.push(KawaseStageSpec {
            pass_id,
            src_tex: prev_handle,
            dst_tex: next_handle,
            src_dim: prev_dim,
            uv_clamp: full_uv,
            is_upsample: true,
        });
        prev_handle = next_handle;
        prev_dim = (dst_w, dst_h);
    }

    let _ = graph
        .compile()
        .expect("BUG: Dual Kawase pyramid RenderGraph must be acyclic");
    let (tex_nodes, schedule) = graph.textures_and_schedule();
    transients.materialize(tex_nodes, schedule, pool);

    for compiled_pass in &schedule.passes {
        let stage = stages
            .iter()
            .find(|s| s.pass_id == compiled_pass.id)
            .expect("BUG: compiled Kawase pass must match a declared stage");
        let src_view = if stage.src_tex == src_handle {
            source_tex.view()
        } else {
            transients
                .get(stage.src_tex)
                .expect("BUG: Kawase source transient slot must resolve")
                .view()
        };
        let dst_view = if stage.dst_tex == out_handle {
            out_tex.view()
        } else {
            transients
                .get(stage.dst_tex)
                .expect("BUG: Kawase destination transient slot must resolve")
                .view()
        };
        let att = &compiled_pass.color_attachments[0];
        let render_pipeline = if stage.is_upsample {
            &pipeline.kawase_up_pipeline
        } else {
            &pipeline.kawase_down_pipeline
        };
        run_blur_sub_pass(
            blur::BlurUniforms::new(
                [stage.src_dim.0 as f32, stage.src_dim.1 as f32],
                0.0,
                0.0,
                stage.uv_clamp,
                kawase_offset,
                tile_code,
                0,
            ),
            BlurPassTarget {
                src_view,
                dst_view,
                ops: wgpu::Operations {
                    load: att.load,
                    store: att.store,
                },
                render_pipeline,
                label: compiled_pass.label,
            },
            pipeline,
            uniform_pool,
            profiler,
            device,
            encoder,
        );
    }
    transients.release(pool);

    out_tex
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
