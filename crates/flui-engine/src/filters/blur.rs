//! Separable Gaussian and Dual Kawase pyramid blur filters with `TileMode`
//! boundary addressing (`Decal`, `Clamp`, `Repeat`, `Mirror`).
//!
//! Small radii (`sigma <= 12.0`), strongly anisotropic kernels, and periodic
//! sub-rect tilings (`Repeat`, `Mirror`) execute the two-pass separable
//! Gaussian shader (`fs_main`). Large isotropic and near-isotropic radii
//! (`sigma > 12.0` with `Decal` or `Clamp`) execute a multi-level Dual Kawase
//! downsample/upsample pyramid (`fs_kawase_down` + `fs_kawase_up`). Every pass
//! writes a target the frame graph bound to its step, for an image filter and
//! for a backdrop read alike (ADR-0429).

use crate::pixel_space::AttachmentOrigin;

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;
use flui_painting::paint::TileMode;
use smallvec::SmallVec;

pub(crate) use pipeline::BlurPipeline;

use crate::{
    filters::pass::{SingleSourceFilterPass, encode_single_source_filter},
    graph::PassTarget,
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

/// Output resolution of the final Dual Kawase upsample pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KawaseTerminal {
    /// Upsample all the way back to level 0 (`fb_dim`).
    FullRes,
    /// For deep pyramids with `levels >= 4` (`sigma > 17`), stop upsampling at
    /// level 1 (half resolution) so the caller's bilinear composite pass
    /// samples the half-res output directly, skipping the full-res 8-tap
    /// upsample pass and cutting the final target's VRAM by 75%.
    HalfRes,
}

/// Minimum Dual Kawase pyramid depth that terminates at half resolution when
/// [`KawaseTerminal::HalfRes`] is requested (`levels = 4` corresponds to
/// `sigma > 17`, where level 0 contributes <= 1.2% of total blur variance).
const HALF_RES_MIN_KAWASE_LEVELS: u32 = 4;

/// Returns `true` when [`apply_blur_with_terminal`] skips the level-0 full-res
/// Dual Kawase upsample pass and produces a half-resolution output texture.
#[must_use]
pub(crate) fn kawase_uses_half_res_terminal(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
    terminal: KawaseTerminal,
) -> bool {
    terminal == KawaseTerminal::HalfRes
        && kawase_pyramid_plan(sigma_x, sigma_y, tile_mode, fb_dim)
            .is_some_and(|(levels, _)| levels >= HALF_RES_MIN_KAWASE_LEVELS)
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
    blur_sampling_work_with_terminal(sigma_x, sigma_y, tile_mode, fb_dim, KawaseTerminal::FullRes)
}

/// Exact `(texture_fetches, subpasses)` executed by [`apply_blur_with_terminal`]
/// over `fb_dim`, or `None` on arithmetic overflow.
#[must_use]
pub(crate) fn blur_sampling_work_with_terminal(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
    terminal: KawaseTerminal,
) -> Option<(usize, usize)> {
    let pixels = (fb_dim.0 as usize).checked_mul(fb_dim.1 as usize)?;
    if let Some((levels, _)) = kawase_pyramid_plan(sigma_x, sigma_y, tile_mode, fb_dim) {
        let half_res = terminal == KawaseTerminal::HalfRes && levels >= HALF_RES_MIN_KAWASE_LEVELS;
        let mut total = if half_res { 0 } else { pixels.checked_mul(8)? };
        for lvl in 1..=levels {
            let mw = (fb_dim.0 >> lvl).max(1) as usize;
            let mh = (fb_dim.1 >> lvl).max(1) as usize;
            let mip_pixels = mw.checked_mul(mh)?;
            let taps_per_mip = if lvl < levels { 5 + 8 } else { 5 };
            total = total.checked_add(mip_pixels.checked_mul(taps_per_mip)?)?;
        }
        let subpasses = (levels as usize)
            .checked_mul(2)?
            .saturating_sub(usize::from(half_res));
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
    blur_target_sizes_with_terminal(sigma_x, sigma_y, tile_mode, fb_dim, KawaseTerminal::FullRes)
}

/// The size of each texture [`apply_blur_with_terminal`] writes over a source
/// of `fb_dim`, in pass order.
#[must_use]
pub(crate) fn blur_target_sizes_with_terminal(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
    terminal: KawaseTerminal,
) -> SmallVec<[(u32, u32); 10]> {
    let (fb_w, fb_h) = fb_dim;
    let mip = |shift: u32| ((fb_w >> shift).max(1), (fb_h >> shift).max(1));
    match kawase_pyramid_plan(sigma_x, sigma_y, tile_mode, fb_dim) {
        Some((levels, _)) => {
            let final_level = u32::from(
                terminal == KawaseTerminal::HalfRes && levels >= HALF_RES_MIN_KAWASE_LEVELS,
            );
            (1..=levels)
                .map(mip)
                .chain((final_level..levels).rev().map(mip))
                .collect::<SmallVec<[(u32, u32); 10]>>()
        }
        None => SmallVec::from_slice(&[fb_dim, fb_dim]),
    }
}

/// The GPU borrows one blur's passes encode through.
pub(crate) struct BlurEncoder<'a> {
    pub(crate) pipeline: &'a BlurPipeline,
    pub(crate) uniform_pool: &'a mut UniformPool,
    pub(crate) profiler: &'a mut crate::device::pass_profiler::GpuPassProfiler,
    pub(crate) device: &'a wgpu::Device,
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
    apply_blur_with_terminal(
        sigma_x,
        sigma_y,
        tile_mode,
        source,
        content_bounds,
        fb_origin,
        fb_dim,
        targets,
        KawaseTerminal::FullRes,
        gpu,
    );
}

/// Blur `source` into `targets` sized by [`blur_target_sizes_with_terminal`].
#[expect(
    clippy::too_many_arguments,
    reason = "the blur's sigma, tile mode, terminal mode and geometry are independent inputs beside its targets and GPU borrows"
)]
pub(crate) fn apply_blur_with_terminal(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    source: &wgpu::TextureView,
    content_bounds: Rect<f64>,
    fb_origin: AttachmentOrigin,
    fb_dim: (u32, u32),
    targets: &[PassTarget],
    terminal: KawaseTerminal,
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
    let sizes = blur_target_sizes_with_terminal(sigma_x, sigma_y, tile_mode, fb_dim, terminal);
    assert_eq!(
        targets.len(),
        sizes.len(),
        "BUG: a blur's caller binds one target per size blur_target_sizes_with_terminal gives"
    );

    uniform_pool.begin_batch();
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
            let uniform = blur::BlurUniforms::new(
                [fb_w as f32, fb_h as f32],
                sigma,
                direction,
                uv_clamp,
                [0.0, 0.0],
                tile_code,
                0,
            );
            encode_single_source_filter(
                SingleSourceFilterPass {
                    label,
                    pipeline: &pipeline.pipeline,
                    bind_group_layout: &pipeline.bind_group_layout,
                    sampler: &pipeline.sampler,
                    uniform_bytes: cast_slice(&[uniform]),
                    source: src_view,
                    target,
                    timestamp_writes: profiler.pass_writes(label),
                },
                uniform_pool,
                device,
                encoder,
            );
        }
        uniform_pool.end_batch();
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
        let uniform = blur::BlurUniforms::new(
            [src_dim.0 as f32, src_dim.1 as f32],
            0.0,
            0.0,
            uv_clamp,
            kawase_offset,
            tile_code,
            0,
        );
        encode_single_source_filter(
            SingleSourceFilterPass {
                label,
                pipeline: render_pipeline,
                bind_group_layout: &pipeline.bind_group_layout,
                sampler: &pipeline.sampler,
                uniform_bytes: cast_slice(&[uniform]),
                source: src_view,
                target,
                timestamp_writes: profiler.pass_writes(label),
            },
            uniform_pool,
            device,
            encoder,
        );
        src_view = &target.view;
        src_dim = size;
    }
    uniform_pool.end_batch();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_res_terminal_skips_full_res_upsample_for_deep_kawase_pyramids() {
        let fb_dim = (1280, 720);
        // levels = 3 (sigma = 13) stays full-res to preserve low-radius precision.
        assert!(!kawase_uses_half_res_terminal(
            13.0,
            13.0,
            TileMode::Clamp,
            fb_dim,
            KawaseTerminal::HalfRes,
        ));
        // levels = 4 (sigma = 24) terminates at half resolution.
        assert!(kawase_uses_half_res_terminal(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            KawaseTerminal::HalfRes,
        ));

        let full_sizes = blur_target_sizes_with_terminal(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            KawaseTerminal::FullRes,
        );
        let half_sizes = blur_target_sizes_with_terminal(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            KawaseTerminal::HalfRes,
        );
        assert_eq!(full_sizes.last().copied(), Some((1280, 720)));
        assert_eq!(half_sizes.last().copied(), Some((640, 360)));
        assert_eq!(half_sizes.len() + 1, full_sizes.len());

        let (full_fetches, full_passes) = blur_sampling_work_with_terminal(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            KawaseTerminal::FullRes,
        )
        .expect("work");
        let (half_fetches, half_passes) = blur_sampling_work_with_terminal(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            KawaseTerminal::HalfRes,
        )
        .expect("work");
        assert_eq!(half_passes + 1, full_passes);
        assert!(
            half_fetches * 2 < full_fetches,
            "skipping level-0 8-tap upsample must cut texture fetches by >50% (full={full_fetches}, half={half_fetches})"
        );
    }
}
