//! Stage geometry shared by frame-graph lowering, filter passes, and replay
//! (ADR-0429, ADR-0458 §3 M10).

use flui_foundation::geometry::Rect;
use flui_painting::paint::DeviceKernel;

use crate::{pixel_space::AttachmentOrigin, record::command_ir::PathShadowOp};

/// Maximum number of consecutive `LayerFilter`s fused into one `ColorChain` pass.
pub(crate) const MAX_FUSED_COLOR_FILTERS: usize = 8;

/// The deviation in texels past which a path shadow's tile takes a coarser texel, along an axis the
/// blur does not lean across. A leaning blur's is that of its shorter way through the axis.
pub(crate) const MAX_SIGMA_TEXELS: f32 = 8.0;

/// The longest deviation in texels of a pass along a leaning blur's line. A texel is then at most
/// that share of the blur's length, which is all it can soften the blur by across the line.
pub(crate) const MAX_LINE_SIGMA_TEXELS: f64 = 24.0;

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

/// One pass of a path shadow's blur: a Gaussian over texels one `step` apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BlurPass {
    /// From one tap to the next, in texels: a whole texel along one axis, and at most as much
    /// along the other.
    pub(crate) step: [f32; 2],
    /// The Gaussian's standard deviation, in steps.
    pub(crate) sigma: f32,
    /// Taps on each side of the centre texel.
    pub(crate) radius: i32,
}

impl BlurPass {
    fn new(step: [f64; 2], sigma: f64) -> Self {
        Self {
            step: step.map(|part| part as f32),
            sigma: sigma as f32,
            radius: ((3.0 * sigma).ceil() as i32).max(1),
        }
    }

    /// The two passes that together blur by `sigma` texels along x and y with `correlation`
    /// between them: along the axis of the smaller sigma by what the larger one does not carry,
    /// then along the line the larger one leans to. With no correlation, across and then down.
    fn pair(sigma: [f64; 2], correlation: f64) -> [Self; 2] {
        let along = usize::from(correlation == 0.0 || sigma[1] >= sigma[0]);
        let beside = 1 - along;
        let unit = |axis: usize| [0, 1].map(|at| if at == axis { 1.0 } else { 0.0 });
        let alone = beside_the_line(correlation);
        let mut line = unit(along);
        line[beside] = correlation * sigma[beside] / sigma[along];
        [
            Self::new(unit(beside), sigma[beside] * alone),
            Self::new(line, sigma[along]),
        ]
    }

    /// The texels it reads for one of its own.
    pub(crate) fn taps(self) -> usize {
        let places = 2 * self.radius.unsigned_abs() as usize + 1;
        if self.step.iter().all(|part| part.fract() == 0.0) {
            places
        } else {
            2 * places
        }
    }
}

/// The share of an axis's deviation that is left at one place of the other axis, for a blur of
/// `correlation` between them.
fn beside_the_line(correlation: f64) -> f64 {
    ((1.0 - correlation) * (1.0 + correlation)).max(0.0).sqrt()
}

/// Where a path shadow's passes run and where its tile lands, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShadowTile {
    /// Where its top-left corner lies on the silhouette, which is drawn at the shadow's offset from
    /// there: a whole texel of the tile is then a whole pixel of the target.
    pub(crate) origin: [f64; 2],
    /// Device pixels per texel along each axis, a whole number of at least one.
    pub(crate) texel: [f64; 2],
    /// The tile's size in texels.
    pub(crate) extent: (u32, u32),
    /// The part of the target the composite writes.
    pub(crate) output: Rect<f64>,
    /// Where its top-left corner lies on the target, on a whole pixel.
    pub(crate) corner: [f64; 2],
    /// The blur, in the texels of the tile.
    pub(crate) passes: [BlurPass; 2],
}

impl ShadowTile {
    /// Device pixels per texel along each axis for `blur` in a tile no texture limit makes
    /// coarser, a whole number of at least one.
    pub(crate) fn texel_of(blur: DeviceKernel) -> [f64; 2] {
        let sigma = blur.lengths();
        let alone = beside_the_line(blur.correlation());
        [0, 1].map(|axis| {
            (sigma[axis] * alone / f64::from(MAX_SIGMA_TEXELS))
                .max(sigma[axis] / MAX_LINE_SIGMA_TEXELS)
                .ceil()
                .max(1.0)
        })
    }

    /// The part of the target a silhouette bounded by `silhouette` reaches, blurred by `blur` and moved
    /// by `offset`; `None` when an input is not finite.
    pub(crate) fn reached(
        silhouette: Rect<f64>,
        blur: DeviceKernel,
        offset: [f32; 2],
    ) -> Option<Rect<f64>> {
        let is_drawn = blur
            .lengths()
            .iter()
            .all(|sigma| sigma.is_finite() && *sigma > 0.0)
            && offset.iter().all(|part| part.is_finite())
            && silhouette.is_finite();
        let [dx, dy] = offset.map(f64::from);
        let moved = Rect::from_ltrb(
            silhouette.left() + dx,
            silhouette.top() + dy,
            silhouette.right() + dx,
            silhouette.bottom() + dy,
        );
        is_drawn.then(|| grown(moved, reach_of(blur)))
    }

    /// The tile of a silhouette bounded by `silhouette`, blurred by `blur` and
    /// moved by `offset`, of which `visible`
    /// shows; `None` when no pixel of it is visible or an input is not finite.
    pub(crate) fn plan(
        silhouette: Rect<f64>,
        blur: DeviceKernel,
        offset: [f32; 2],
        visible: Rect<f64>,
        max_extent: u32,
    ) -> Option<Self> {
        let reached = Self::reached(silhouette, blur, offset)?;
        if !visible.is_finite() {
            return None;
        }
        let sigma = blur.lengths();
        let [dx, dy] = offset.map(f64::from);
        let output = reached
            .intersect(&visible)
            .filter(|rect| rect.width() > 0.0 && rect.height() > 0.0)?;
        let wanted = Self::texel_of(blur);
        let limit = f64::from(max_extent.max(1));
        // Past what the blur reaches every pass writes zero. A coarser texel is read between it and the
        // next, which is to be the tile's too. A tile no texture holds takes a texel as coarse as it needs.
        let mut texel = wanted;
        let ([left, top], size) = loop {
            let edge = texel.map(|texel| if texel > 1.0 { texel } else { 0.0 });
            let padded = grown(output, reach_of(blur)).intersect(&grown(reached, edge))?;
            let corner = [padded.left().floor(), padded.top().floor()];
            let size = [
                padded.right().ceil() - corner[0],
                padded.bottom().ceil() - corner[1],
            ];
            let needed = [0, 1].map(|axis| texel[axis].max((size[axis] / limit).ceil()));
            if needed == texel {
                break (corner, size);
            }
            texel = needed;
        };
        let count = [0, 1].map(|axis| (size[axis] / texel[axis]).ceil().clamp(1.0, limit));
        let sigma_texels = [0, 1].map(|axis| sigma[axis] / texel[axis]);
        Some(Self {
            origin: [left - dx, top - dy],
            texel,
            extent: (count[0] as u32, count[1] as u32),
            output,
            corner: [left, top],
            passes: BlurPass::pair(sigma_texels, blur.correlation()),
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
        let visible = match (op.shown_as, op.scissor) {
            (Some(shown), _) => shown.output?,
            (None, Some(scissor)) => attachment.intersect(&scissor.bounds())?,
            (None, None) => attachment,
        };
        Self::plan(op.device_bounds, op.blur, op.offset, visible, max_extent)
    }
}

/// How far `blur` spreads a silhouette along x and y, in device pixels.
fn reach_of(blur: DeviceKernel) -> [f64; 2] {
    blur.lengths().map(|sigma| (3.0 * sigma).ceil() + 1.0)
}

fn grown(rect: Rect<f64>, [x, y]: [f64; 2]) -> Rect<f64> {
    Rect::from_ltrb(
        rect.left() - x,
        rect.top() - y,
        rect.right() + x,
        rect.bottom() + y,
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tight_attachment_bounds_rejects_empty_and_inverted_fractional_rects() {
        let origin = AttachmentOrigin::ROOT;
        let viewport = (100, 100);
        assert_eq!(
            tight_attachment_bounds(Rect::from_ltrb(10.6, 20.6, 10.4, 20.4), origin, viewport,),
            None,
            "inverted sub-pixel rect must not round outward to a 1x1 attachment"
        );
        assert_eq!(
            tight_attachment_bounds(Rect::from_ltrb(10.3, 20.3, 10.3, 30.0), origin, viewport,),
            None,
            "zero-width fractional rect must not round outward to a 1px-wide attachment"
        );
        assert_eq!(
            tight_attachment_bounds(Rect::from_ltrb(10.3, 20.3, 10.7, 20.7), origin, viewport,),
            Some((AttachmentOrigin::new(10, 20), (1, 1))),
        );
    }
}
