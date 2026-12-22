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

pub(crate) use crate::record::stage_geometry::{
    BlurRoute, BlurTerminal, blur_ends_reduced, blur_route, route_target_sizes,
};

/// The GPU borrows one blur's passes encode through.
pub(crate) struct BlurEncoder<'a> {
    pub(crate) pipeline: &'a BlurPipeline,
    pub(crate) uniform_pool: &'a mut UniformPool,
    pub(crate) profiler: &'a mut crate::device::timestamps::PassScopeSeat,
    pub(crate) device: &'a wgpu::Device,
    pub(crate) encoder: &'a mut crate::device::encoder::FrameEncoder,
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

/// Blur `source` with `tile_mode` boundary semantics into `targets`, one per
/// pass, sized by [`blur_target_sizes_with_terminal`](crate::record::stage_geometry::blur_target_sizes_with_terminal); the last holds the
/// result.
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
    use crate::record::stage_geometry::{
        blur_sampling_work_with_terminal, blur_target_sizes_with_terminal,
    };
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
            blur_target_sizes_with_terminal(
                100.0,
                10.0,
                TileMode::Repeat,
                (1280, 720),
                BlurTerminal::FullRes
            )
            .as_slice(),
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
