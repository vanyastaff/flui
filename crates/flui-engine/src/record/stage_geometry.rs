//! Stage geometry shared by frame-graph lowering, filter passes, and replay
//! (ADR-0429, ADR-0458 §3 M10).

use flui_foundation::geometry::Rect;
use flui_painting::paint::{ImageFilter, TileMode};
use smallvec::SmallVec;

use crate::{pixel_space::AttachmentOrigin, record::command_ir::PathShadowOp};

/// Maximum number of consecutive `LayerFilter`s fused into one `ColorChain` pass.
pub(crate) const MAX_FUSED_COLOR_FILTERS: usize = 8;

/// Maximum blur sigma in texels for a path-shadow tile before downscaling.
pub(crate) const MAX_SIGMA_TEXELS: f32 = 8.0;

/// Minimum Dual Kawase pyramid depth that terminates at half resolution when
/// [`BlurTerminal::Reduced`] is requested.
pub(crate) const HALF_RES_MIN_KAWASE_LEVELS: u32 = 4;

/// Number of render passes `layer_chain` / `fold_layer_filter_chain` emits for
/// `filter_count` consecutive `LayerFilter`s.
#[inline]
pub(crate) const fn fused_pass_count(filter_count: usize) -> usize {
    if filter_count <= 1 {
        filter_count
    } else {
        filter_count.div_ceil(MAX_FUSED_COLOR_FILTERS)
    }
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

/// How a blur pass draws over a source of some size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BlurRoute {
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
pub(crate) fn blur_route(
    sigma_x: f32,
    sigma_y: f32,
    tile_mode: TileMode,
    fb_dim: (u32, u32),
) -> BlurRoute {
    if let Some((levels, offset)) = kawase_pyramid_plan(sigma_x, sigma_y, tile_mode, fb_dim) {
        return BlurRoute::Kawase { levels, offset };
    }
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
    /// so the caller's bilinear composite samples the smaller output directly.
    Reduced,
}

/// Returns `true` when `apply_blur_with_terminal` leaves its output smaller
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

/// Exact `(texture_fetches, subpasses)` executed by a blur over `fb_dim`,
/// or `None` on arithmetic overflow.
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
                if index < halvings || index > halvings + 1 {
                    total = total.checked_add(area(size)?)?;
                }
            }
            Some((total, sizes.len()))
        }
    }
}

/// The size of each texture a blur writes over a source of `fb_dim`, in pass
/// order.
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

pub(crate) fn route_target_sizes(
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

/// Where a path shadow's passes run and where its tile lands, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShadowTile {
    /// The tile's top-left corner.
    pub(crate) origin: [f64; 2],
    /// Device pixels per texel along each axis, a whole number of at least one.
    pub(crate) texel: [f64; 2],
    /// The tile's size in texels.
    pub(crate) extent: (u32, u32),
    /// The part of the target the composite writes.
    pub(crate) output: Rect<f64>,
    /// The part of the tile shown at `output`, `[u0, v0, u1, v1]`.
    pub(crate) uv: [f32; 4],
    /// The Gaussian's standard deviation along each axis, in texels.
    pub(crate) sigma_texels: [f32; 2],
    /// Taps on each side of a blur pass's centre texel along each axis.
    pub(crate) radius: [i32; 2],
}

impl ShadowTile {
    /// The tile of a silhouette bounded by `silhouette`, blurred by `sigma`
    /// (along device x, then y) and moved by `offset`, of which `visible`
    /// shows; `None` when no pixel of it is visible or an input is not finite.
    pub(crate) fn plan(
        silhouette: Rect<f64>,
        sigma: [f32; 2],
        offset: [f32; 2],
        visible: Rect<f64>,
        max_extent: u32,
    ) -> Option<Self> {
        let sigma = sigma.map(f64::from);
        let [dx, dy] = offset.map(f64::from);
        if !(sigma.iter().all(|sigma| sigma.is_finite() && *sigma > 0.0)
            && dx.is_finite()
            && dy.is_finite()
            && silhouette.is_finite()
            && visible.is_finite())
        {
            return None;
        }
        let [reach_x, reach_y] = sigma.map(|sigma| (3.0 * sigma).ceil() + 1.0);
        let grown = |rect: Rect<f64>, x: f64, y: f64| {
            Rect::from_ltrb(
                rect.left() - x,
                rect.top() - y,
                rect.right() + x,
                rect.bottom() + y,
            )
        };
        let moved = |rect: Rect<f64>, x: f64, y: f64| {
            Rect::from_ltrb(
                rect.left() + x,
                rect.top() + y,
                rect.right() + x,
                rect.bottom() + y,
            )
        };
        let output = grown(moved(silhouette, dx, dy), reach_x, reach_y)
            .intersect(&visible)
            .filter(|rect| rect.width() > 0.0 && rect.height() > 0.0)?;
        let source = moved(output, -dx, -dy);
        let padded = grown(source, reach_x, reach_y);
        let left = padded.left().floor();
        let top = padded.top().floor();
        let size = [padded.right().ceil() - left, padded.bottom().ceil() - top];
        let limit = f64::from(max_extent.max(1));
        let texel = [0, 1].map(|axis| {
            (sigma[axis] / f64::from(MAX_SIGMA_TEXELS))
                .ceil()
                .max((size[axis] / limit).ceil())
                .max(1.0)
        });
        let count = [0, 1].map(|axis| (size[axis] / texel[axis]).ceil().clamp(1.0, limit));
        let span = [0, 1].map(|axis| count[axis] * texel[axis]);
        let sigma_texels = [0, 1].map(|axis| sigma[axis] / texel[axis]);
        Some(Self {
            origin: [left, top],
            texel,
            extent: (count[0] as u32, count[1] as u32),
            output,
            uv: [
                ((source.left() - left) / span[0]) as f32,
                ((source.top() - top) / span[1]) as f32,
                ((source.right() - left) / span[0]) as f32,
                ((source.bottom() - top) / span[1]) as f32,
            ],
            sigma_texels: sigma_texels.map(|sigma| sigma as f32),
            radius: sigma_texels.map(|sigma| ((3.0 * sigma).ceil() as i32).max(1)),
        })
    }

    /// The tile of `op` drawn into an attachment of `size` at `origin`.
    pub(crate) fn visible_tile(
        op: &PathShadowOp,
        origin: AttachmentOrigin,
        size: (u32, u32),
        max_extent: u32,
    ) -> Option<Self> {
        let attachment = Rect::from_xywh(
            origin.x as f64,
            origin.y as f64,
            f64::from(size.0),
            f64::from(size.1),
        );
        let visible = match op.scissor {
            Some(scissor) => attachment.intersect(&scissor.bounds())?,
            None => attachment,
        };
        Self::plan(op.device_bounds, op.sigma, op.offset, visible, max_extent)
    }
}

/// Computes the integer-aligned intersection of `bounds` with the current
/// attachment `[origin .. origin + viewport_size]`. Returns `None` when
/// the intersection is empty.
pub(crate) fn tight_attachment_bounds(
    bounds: Rect<f64>,
    attachment_origin: AttachmentOrigin,
    viewport_size: (u32, u32),
) -> Option<(AttachmentOrigin, (u32, u32))> {
    let (vp_w, vp_h) = viewport_size;
    if vp_w == 0 || vp_h == 0 {
        return None;
    }
    if bounds.left().is_finite()
        && bounds.top().is_finite()
        && bounds.right().is_finite()
        && bounds.bottom().is_finite()
    {
        if bounds.is_empty() {
            return None;
        }
        let att_left = attachment_origin.x;
        let att_top = attachment_origin.y;
        let att_right = att_left + i64::from(vp_w);
        let att_bottom = att_top + i64::from(vp_h);

        let left = (bounds.left().floor() as i64).clamp(att_left, att_right);
        let top = (bounds.top().floor() as i64).clamp(att_top, att_bottom);
        let right = (bounds.right().ceil() as i64).clamp(att_left, att_right);
        let bottom = (bounds.bottom().ceil() as i64).clamp(att_top, att_bottom);
        let w = (right - left).max(0) as u32;
        let h = (bottom - top).max(0) as u32;
        if w == 0 || h == 0 {
            return None;
        }
        Some((AttachmentOrigin::new(left, top), (w, h)))
    } else {
        Some((attachment_origin, viewport_size))
    }
}

/// Inverts a 2D affine matrix given in 3x3 row-major form, returning the two
/// uniform rows `[ia, ib, itx, 0]` and `[ic, id, ity, 0]`.
pub(crate) fn invert_3x3_affine(matrix: Option<[[f64; 3]; 3]>) -> ([f32; 4], [f32; 4]) {
    let Some(rows) = matrix else {
        return ([1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]);
    };
    let m00 = rows[0][0];
    let m01 = rows[0][1];
    let tx = rows[0][2];
    let m10 = rows[1][0];
    let m11 = rows[1][1];
    let ty = rows[1][2];
    let det = m00 * m11 - m01 * m10;
    if !det.is_finite() || det.abs() < 1e-12 {
        return ([1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]);
    }
    let inv_det = 1.0 / det;
    let ia = m11 * inv_det;
    let ib = -m01 * inv_det;
    let ic = -m10 * inv_det;
    let id = m00 * inv_det;
    let itx = -(ia * tx + ib * ty);
    let ity = -(ic * tx + id * ty);
    (
        [ia as f32, ib as f32, itx as f32, 0.0],
        [ic as f32, id as f32, ity as f32, 0.0],
    )
}
