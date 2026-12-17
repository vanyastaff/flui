//! Gaussian and Dual Kawase pyramid blur filters with `TileMode` boundary
//! addressing (`Decal`, `Clamp`, `Repeat`, `Mirror`).
//!
//! A blur takes one of three routes, and no pass of any reads more than
//! [`MAX_BLUR_RADIUS`](flui_painting::paint::MAX_BLUR_RADIUS) texels on each side of a pixel:
//! - two full-resolution Gaussian passes (`fs_main`), when the kernel of
//!   each axis fits;
//! - the Dual Kawase pyramid (`fs_kawase_down` + `fs_kawase_up`), for a
//!   near-isotropic sigma above 12 with `Decal` or `Clamp` edges that a
//!   pyramid of depth 3 to 5 draws (`ImageFilter::desired_kawase_levels`);
//! - otherwise the input halved along each axis whose kernel does not fit
//!   (`ImageFilter::blur_downsample_levels`), two Gaussian passes there and a
//!   bilinear upsampling, for any tile mode and any anisotropy.
//!
//! Every pass writes a target the frame graph bound to its step, for an
//! image filter and for a backdrop read alike (ADR-0429).

use crate::pixel_space::AttachmentOrigin;

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;
use flui_painting::paint::{ImageFilter, TileMode};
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

/// Grid alignment (in device pixels) that keeps the texel centers of a
/// pyramid or a halved input invariant under viewport cropping and integer
/// scene translation.
#[must_use]
pub(crate) fn blur_grid_alignment(sigma_x: f32, sigma_y: f32, tile_mode: TileMode) -> f64 {
    let kawase = ImageFilter::desired_kawase_levels(sigma_x, sigma_y, tile_mode).unwrap_or(0);
    let halvings = ImageFilter::blur_downsample_levels(f64::from(sigma_x))
        .max(ImageFilter::blur_downsample_levels(f64::from(sigma_y)));
    f64::from(1_u32 << kawase.max(halvings).max(1))
}

/// Select pyramid depth `L` (`1..=5`) and variance-matched Kawase tap offsets
/// `[offset_x, offset_y]` for `fb_dim`, or `None` when a Gaussian route is
/// preferred.
#[must_use]
pub(crate) fn kawase_pyramid_plan(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
) -> Option<(u32, [f32; 2])> {
    let desired = ImageFilter::desired_kawase_levels(sigma_x, sigma_y, tile_mode)?;
    let (fb_w, fb_h) = fb_dim;
    let mut levels = desired;
    while levels > 0 && ((fb_w >> levels) < 4 || (fb_h >> levels) < 4) {
        levels -= 1;
    }
    if levels == 0 {
        return None;
    }
    let offset_x = ImageFilter::kawase_tap_offset(f64::from(sigma_x), levels)?;
    let offset_y = ImageFilter::kawase_tap_offset(f64::from(sigma_y), levels)?;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a tap offset is at most 2.6 texels"
    )]
    Some((levels, [offset_x as f32, offset_y as f32]))
}

/// How [`apply_blur_with_terminal`] draws a blur over a source of some size.
#[derive(Debug, Clone, Copy, PartialEq)]
enum BlurRoute {
    /// Two full-resolution Gaussian passes reading `radius` texels on each
    /// side, along x and then y.
    Separable { radius: [u32; 2] },
    /// The Dual Kawase pyramid of `levels` with its tap offsets.
    Kawase { levels: u32, offset: [f32; 2] },
    /// The source halved `levels` times along each axis, two Gaussian passes
    /// of `sigma` (in the halved texels) reading `radius` texels on each
    /// side, and a bilinear upsampling back to the source's size.
    Reduced {
        levels: [u32; 2],
        sigma: [f32; 2],
        radius: [u32; 2],
    },
}

/// The route of a blur of `(sigma_x, sigma_y)` over a source of `fb_dim`.
fn blur_route(sigma_x: f32, sigma_y: f32, tile_mode: TileMode, fb_dim: (u32, u32)) -> BlurRoute {
    if let Some((levels, offset)) = kawase_pyramid_plan(sigma_x, sigma_y, tile_mode, fb_dim) {
        return BlurRoute::Kawase { levels, offset };
    }
    // An axis halves until its kernel fits or one more halving would leave
    // fewer than two texels; past that its kernel is cut at the bound.
    let axis = |sigma: f32, dim: u32| -> (u32, f32, u32) {
        let sigma = f64::from(sigma.max(0.0));
        let mut levels = ImageFilter::blur_downsample_levels(sigma);
        while levels > 0 && (dim >> levels) < 2 {
            levels -= 1;
        }
        let texel = f64::from(dim) / f64::from((dim >> levels).max(1));
        let sigma = if levels == 0 {
            sigma
        } else {
            ImageFilter::blur_reduced_sigma(sigma, texel)
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the pass's sigma is the caller's finite f32 sigma or smaller"
        )]
        let sigma = sigma as f32;
        (levels, sigma, crate::record::effects::kernel_radius(sigma))
    };
    let (level_x, reduced_x, radius_x) = axis(sigma_x, fb_dim.0);
    let (level_y, reduced_y, radius_y) = axis(sigma_y, fb_dim.1);
    if level_x == 0 && level_y == 0 {
        BlurRoute::Separable {
            radius: [radius_x, radius_y],
        }
    } else {
        BlurRoute::Reduced {
            levels: [level_x, level_y],
            sigma: [reduced_x, reduced_y],
            radius: [radius_x, radius_y],
        }
    }
}

/// The resolution a blur's last pass writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlurTerminal {
    /// The source's size (`fb_dim`).
    FullRes,
    /// A deep Dual Kawase pyramid (`levels >= 4`, `sigma > 17`) stops at
    /// level 1, and a Gaussian over a halved source stops at its halved size,
    /// so the caller's bilinear composite samples the smaller output
    /// directly, skipping a full-resolution pass and its target.
    Reduced,
}

/// Minimum Dual Kawase pyramid depth that terminates at half resolution when
/// [`BlurTerminal::Reduced`] is requested (`levels = 4` corresponds to
/// `sigma > 17`, where level 0 contributes <= 1.2% of total blur variance).
const HALF_RES_MIN_KAWASE_LEVELS: u32 = 4;

/// Returns `true` when [`apply_blur_with_terminal`] leaves its output smaller
/// than `fb_dim`, for the caller's composite to sample bilinearly.
#[must_use]
pub(crate) fn blur_ends_reduced(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
    terminal: BlurTerminal,
) -> bool {
    terminal == BlurTerminal::Reduced
        && match blur_route(sigma_x, sigma_y, tile_mode, fb_dim) {
            BlurRoute::Separable { .. } => false,
            BlurRoute::Kawase { levels, .. } => levels >= HALF_RES_MIN_KAWASE_LEVELS,
            BlurRoute::Reduced { .. } => true,
        }
}

/// Exact `(texture_fetches, subpasses)` executed by [`apply_blur`] over `fb_dim`,
/// or `None` on arithmetic overflow.
///
/// Dual Kawase executes `levels` 5-tap downsamples and `levels` 8-tap upsamples
/// across `1/4^l` mip targets (`O(pixels)` fetches independent of `sigma`);
/// a Gaussian executes `2r + 1` fetches per pixel and axis at the resolution
/// it runs at, at most [`MAX_BLUR_RADIUS`](flui_painting::paint::MAX_BLUR_RADIUS) for `r`, and one fetch per pixel
/// of each halving and of the upsampling.
#[must_use]
pub(crate) fn blur_sampling_work(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
) -> Option<(usize, usize)> {
    blur_sampling_work_with_terminal(sigma_x, sigma_y, tile_mode, fb_dim, BlurTerminal::FullRes)
}

/// Exact `(texture_fetches, subpasses)` executed by [`apply_blur_with_terminal`]
/// over `fb_dim`, or `None` on arithmetic overflow.
#[must_use]
pub(crate) fn blur_sampling_work_with_terminal(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
    terminal: BlurTerminal,
) -> Option<(usize, usize)> {
    let area = |(width, height): (u32, u32)| (width as usize).checked_mul(height as usize);
    let pixels = area(fb_dim)?;
    let route = blur_route(sigma_x, sigma_y, tile_mode, fb_dim);
    match route {
        BlurRoute::Kawase { levels, .. } => {
            let half_res =
                terminal == BlurTerminal::Reduced && levels >= HALF_RES_MIN_KAWASE_LEVELS;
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
        }
        BlurRoute::Separable { radius } => {
            let taps = (radius[0] as usize)
                .checked_add(radius[1] as usize)?
                .checked_mul(2)?
                .checked_add(2)?;
            Some((pixels.checked_mul(taps)?, 2))
        }
        BlurRoute::Reduced { levels, radius, .. } => {
            let sizes = route_target_sizes(route, fb_dim, terminal);
            let halvings = levels[0].max(levels[1]) as usize;
            let reduced = area(sizes[halvings])?;
            let gaussian = (radius[0] as usize)
                .checked_add(radius[1] as usize)?
                .checked_mul(2)?
                .checked_add(2)?;
            let mut total = reduced.checked_mul(gaussian)?;
            for (index, &size) in sizes.iter().enumerate() {
                // Each halving and the upsampling read one bilinear fetch.
                if index < halvings || index > halvings + 1 {
                    total = total.checked_add(area(size)?)?;
                }
            }
            Some((total, sizes.len()))
        }
    }
}

/// The size of each texture [`apply_blur`] writes over a source of `fb_dim`,
/// in pass order: the H and V outputs of the separable Gaussian; the
/// `levels` downsampled mips, the `levels - 1` upsampled ones and the
/// full-size output of the Dual Kawase pyramid; or the halvings, the H and
/// V outputs at the halved size and the full-size upsampling.
#[must_use]
pub(crate) fn blur_target_sizes(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
) -> SmallVec<[(u32, u32); 10]> {
    blur_target_sizes_with_terminal(sigma_x, sigma_y, tile_mode, fb_dim, BlurTerminal::FullRes)
}

/// The size of each texture [`apply_blur_with_terminal`] writes over a source
/// of `fb_dim`, in pass order.
#[must_use]
pub(crate) fn blur_target_sizes_with_terminal(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
    terminal: BlurTerminal,
) -> SmallVec<[(u32, u32); 10]> {
    route_target_sizes(
        blur_route(sigma_x, sigma_y, tile_mode, fb_dim),
        fb_dim,
        terminal,
    )
}

fn route_target_sizes(
    route: BlurRoute,
    fb_dim: (u32, u32),
    terminal: BlurTerminal,
) -> SmallVec<[(u32, u32); 10]> {
    let (fb_w, fb_h) = fb_dim;
    match route {
        BlurRoute::Kawase { levels, .. } => {
            let mip = |shift: u32| ((fb_w >> shift).max(1), (fb_h >> shift).max(1));
            let final_level = u32::from(
                terminal == BlurTerminal::Reduced && levels >= HALF_RES_MIN_KAWASE_LEVELS,
            );
            (1..=levels)
                .map(mip)
                .chain((final_level..levels).rev().map(mip))
                .collect::<SmallVec<[(u32, u32); 10]>>()
        }
        BlurRoute::Separable { .. } => SmallVec::from_slice(&[fb_dim, fb_dim]),
        BlurRoute::Reduced {
            levels: [level_x, level_y],
            ..
        } => {
            let halved = |step: u32| {
                (
                    (fb_w >> step.min(level_x)).max(1),
                    (fb_h >> step.min(level_y)).max(1),
                )
            };
            let halvings = level_x.max(level_y);
            let reduced = halved(halvings);
            let mut sizes = (1..=halvings)
                .map(halved)
                .collect::<SmallVec<[(u32, u32); 10]>>();
            sizes.extend([reduced, reduced]);
            if terminal == BlurTerminal::FullRes {
                sizes.push(fb_dim);
            }
            sizes
        }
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

/// Blur `source` with `tile_mode` boundary semantics into `targets`, one per
/// pass, sized as [`blur_target_sizes`] gives; the last holds the result.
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
        BlurTerminal::FullRes,
        gpu,
    );
}

/// One pass of a blur: the `fs_main` Gaussian (a zero sigma resamples) or a
/// Kawase step, what it reads and the rect its tile mode addresses, in UV.
struct BlurStep<'a> {
    label: &'static str,
    pipeline: &'a wgpu::RenderPipeline,
    sigma: f32,
    direction: f32,
    radius: u32,
    uv_clamp: [f32; 4],
}

/// Blur `source` into `targets` sized by [`blur_target_sizes_with_terminal`].
///
/// `content_bounds` is the input's support in root pixels: where a `Decal`
/// edge turns transparent, a `Clamp` edge repeats its texel, and the period
/// `Repeat` and `Mirror` tile.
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
    terminal: BlurTerminal,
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

    // A period that leaves the frame tiles what the frame holds of it: the
    // planner widens the frame to hold the part a wrapped tap reads only
    // while the frame stays bounded.
    let content_bounds = if matches!(tile_mode, TileMode::Repeat | TileMode::Mirror) {
        let frame = Rect::from_xywh(
            fb_origin_x as f64,
            fb_origin_y as f64,
            f64::from(fb_w),
            f64::from(fb_h),
        );
        content_bounds.intersect(&frame).unwrap_or(frame)
    } else {
        content_bounds
    };
    let content_rect_uv_h = [
        ((content_bounds.left() - fb_origin_x as f64) / f64::from(fb_w as f32)) as f32,
        ((content_bounds.top() - fb_origin_y as f64) / f64::from(fb_h as f32)) as f32,
        ((content_bounds.right() - fb_origin_x as f64) / f64::from(fb_w as f32)) as f32,
        ((content_bounds.bottom() - fb_origin_y as f64) / f64::from(fb_h as f32)) as f32,
    ];
    // The H pass spreads the content across every column, so the V pass
    // addresses its tile mode along y alone.
    let content_rect_uv_v = if tile_mode == TileMode::Decal {
        [0.0_f32, 0.0, 1.0, 1.0]
    } else {
        [0.0_f32, content_rect_uv_h[1], 1.0, content_rect_uv_h[3]]
    };
    let full_uv = [0.0_f32, 0.0, 1.0, 1.0];
    let route = blur_route(sigma_x, sigma_y, tile_mode, fb_dim);
    let sizes = route_target_sizes(route, fb_dim, terminal);
    assert_eq!(
        targets.len(),
        sizes.len(),
        "BUG: a blur's caller binds one target per size blur_target_sizes_with_terminal gives"
    );

    // A Gaussian step weights its taps by the kernel sigma, which draws
    // `sigma` under the truncation `radius` applies.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the kernel sigma of an f32 sigma is 1.4% wider"
    )]
    let gaussian = |label, sigma: f32, direction, radius, uv_clamp| BlurStep {
        label,
        pipeline: &pipeline.pipeline,
        sigma: ImageFilter::blur_kernel_sigma(f64::from(sigma)) as f32,
        direction,
        radius,
        uv_clamp,
    };
    let (kawase_offset, steps): ([f32; 2], SmallVec<[BlurStep<'_>; 10]>) = match route {
        BlurRoute::Separable { radius } => (
            [0.0; 2],
            [
                gaussian("Blur H Pass", sigma_x, 0.0, radius[0], content_rect_uv_h),
                gaussian("Blur V Pass", sigma_y, 1.0, radius[1], content_rect_uv_v),
            ]
            .into_iter()
            .collect(),
        ),
        BlurRoute::Kawase { levels, offset } => (
            offset,
            (0..sizes.len())
                .map(|index| {
                    let (uv_clamp, pipeline, label) = if index >= levels as usize {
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
                    BlurStep {
                        label,
                        pipeline,
                        sigma: 0.0,
                        direction: 0.0,
                        radius: 0,
                        uv_clamp,
                    }
                })
                .collect(),
        ),
        BlurRoute::Reduced {
            levels,
            sigma,
            radius,
        } => {
            // The first halving addresses the tile mode over the content and
            // so writes its extension across the whole frame. Past it a
            // `Decal` or `Clamp` edge is the frame's own, while a periodic
            // one keeps the content's period for the taps past the frame.
            let periodic = matches!(tile_mode, TileMode::Repeat | TileMode::Mirror);
            let (gaussian_h, gaussian_v) = if periodic {
                (content_rect_uv_h, content_rect_uv_v)
            } else {
                (full_uv, full_uv)
            };
            let halvings = levels[0].max(levels[1]) as usize;
            let steps = (0..sizes.len())
                .map(|index| {
                    if index < halvings {
                        let uv_clamp = if index == 0 {
                            content_rect_uv_h
                        } else {
                            full_uv
                        };
                        gaussian("Blur Downsample", 0.0, 0.0, 0, uv_clamp)
                    } else if index == halvings {
                        gaussian("Blur Reduced H Pass", sigma[0], 0.0, radius[0], gaussian_h)
                    } else if index == halvings + 1 {
                        gaussian("Blur Reduced V Pass", sigma[1], 1.0, radius[1], gaussian_v)
                    } else {
                        gaussian("Blur Upsample", 0.0, 0.0, 0, full_uv)
                    }
                })
                .collect::<SmallVec<[BlurStep<'_>; 10]>>();
            ([0.0; 2], steps)
        }
    };

    uniform_pool.begin_batch();
    let mut src_view = source;
    let mut src_dim = fb_dim;
    for ((step, target), &size) in steps.iter().zip(targets).zip(&sizes) {
        let uniform = blur::BlurUniforms::new(
            [src_dim.0 as f32, src_dim.1 as f32],
            step.sigma,
            step.direction,
            step.uv_clamp,
            kawase_offset,
            tile_code,
            step.radius,
        );
        encode_single_source_filter(
            SingleSourceFilterPass {
                label: step.label,
                pipeline: step.pipeline,
                bind_group_layout: &pipeline.bind_group_layout,
                sampler: &pipeline.sampler,
                uniform_bytes: cast_slice(&[uniform]),
                source: src_view,
                target,
                timestamp_writes: profiler.pass_writes(step.label),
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
    use flui_painting::paint::MAX_BLUR_RADIUS;

    /// Every pass of a blur of sigma 100 on 10, either way round and in
    /// every tile mode, reads at most `MAX_BLUR_RADIUS` texels on each side:
    /// the wide axis is halved and the narrow one is not, and the whole blur
    /// samples a bounded number of texels per pixel of its frame, whether the
    /// frame holds the blur's reach or is a backdrop copy narrower than it.
    #[test]
    fn a_blur_of_sigma_100_on_10_fits_the_sample_bound() {
        let bound = MAX_BLUR_RADIUS as usize;
        for tile_mode in [
            TileMode::Decal,
            TileMode::Clamp,
            TileMode::Repeat,
            TileMode::Mirror,
        ] {
            for fb_dim in [(1280, 720), (720, 1280), (96, 40), (3, 3)] {
                for (sigma_x, sigma_y) in [(100.0, 10.0), (10.0, 100.0)] {
                    let route = blur_route(sigma_x, sigma_y, tile_mode, fb_dim);
                    let radius = match route {
                        BlurRoute::Separable { radius } | BlurRoute::Reduced { radius, .. } => {
                            radius
                        }
                        BlurRoute::Kawase { .. } => {
                            panic!("an anisotropic blur takes no Kawase pyramid")
                        }
                    };
                    assert!(
                        radius.iter().all(|&radius| radius <= MAX_BLUR_RADIUS),
                        "{tile_mode:?} ({sigma_x}, {sigma_y}) over {fb_dim:?}: radii {radius:?}"
                    );
                    let pixels = fb_dim.0 as usize * fb_dim.1 as usize;
                    for terminal in [BlurTerminal::FullRes, BlurTerminal::Reduced] {
                        let (work, _) = blur_sampling_work_with_terminal(
                            sigma_x, sigma_y, tile_mode, fb_dim, terminal,
                        )
                        .expect("work");
                        assert!(
                            work <= pixels * (4 * bound + 5),
                            "{tile_mode:?} ({sigma_x}, {sigma_y}) over {fb_dim:?}: {work} fetches over {pixels} pixels"
                        );
                    }
                }
            }
        }
        let BlurRoute::Reduced { levels, .. } =
            blur_route(100.0, 10.0, TileMode::Repeat, (1280, 720))
        else {
            panic!("a sigma of 100 halves its input");
        };
        assert_eq!(levels, [4, 0], "only the wide axis is halved");
        assert_eq!(
            blur_target_sizes(100.0, 10.0, TileMode::Repeat, (1280, 720)).as_slice(),
            [
                (640, 720),
                (320, 720),
                (160, 720),
                (80, 720),
                (80, 720),
                (80, 720),
                (1280, 720)
            ],
        );
    }

    #[test]
    fn half_res_terminal_skips_full_res_upsample_for_deep_kawase_pyramids() {
        let fb_dim = (1280, 720);
        // levels = 3 (sigma = 13) stays full-res to preserve low-radius precision.
        assert!(!blur_ends_reduced(
            13.0,
            13.0,
            TileMode::Clamp,
            fb_dim,
            BlurTerminal::Reduced,
        ));
        // levels = 4 (sigma = 24) terminates at half resolution.
        assert!(blur_ends_reduced(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            BlurTerminal::Reduced,
        ));

        let full_sizes = blur_target_sizes_with_terminal(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            BlurTerminal::FullRes,
        );
        let half_sizes = blur_target_sizes_with_terminal(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            BlurTerminal::Reduced,
        );
        assert_eq!(full_sizes.last().copied(), Some((1280, 720)));
        assert_eq!(half_sizes.last().copied(), Some((640, 360)));
        assert_eq!(half_sizes.len() + 1, full_sizes.len());

        let (full_fetches, full_passes) = blur_sampling_work_with_terminal(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            BlurTerminal::FullRes,
        )
        .expect("work");
        let (half_fetches, half_passes) = blur_sampling_work_with_terminal(
            24.0,
            24.0,
            TileMode::Clamp,
            fb_dim,
            BlurTerminal::Reduced,
        )
        .expect("work");
        assert_eq!(half_passes + 1, full_passes);
        assert!(
            half_fetches * 2 < full_fetches,
            "skipping level-0 8-tap upsample must cut texture fetches by >50% (full={full_fetches}, half={half_fetches})"
        );
    }
}
