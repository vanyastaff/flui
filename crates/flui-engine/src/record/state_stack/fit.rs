//! The one way a rectangle reaches the device grid (ADR-0425 §4).
//!
//! A pipeline that bakes a rectangle parallel to the axes takes a [`GridRect`], and only
//! [`GpuStateStack::fit_edges`] makes one, so no such pipeline can draw a rectangle that skipped
//! the grid. A pipeline that draws between pixels takes the [`NotSnapped`] that sent the draw
//! there. A bound that keeps every pixel its geometry reaches goes through
//! [`GpuStateStack::fit_cover`].

use flui_foundation::geometry::{DeviceCoord, Point, Rect};

use super::GpuStateStack;
use crate::record::ctm::Ctm;

/// A rectangle on the grid, which only a `Direct` grid yields. `device` is its image, on pixel
/// boundaries; `local` is the rectangle the drawing transform maps onto `device`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridRect {
    local: Rect<f64>,
    device: Rect<f64>,
}

impl GridRect {
    /// The rectangle, in the space a draw records, that the drawing transform maps onto
    /// [`Self::device`].
    pub(crate) const fn local(&self) -> Rect<f64> {
        self.local
    }

    /// The rectangle's image on the device, every edge a whole pixel.
    pub(crate) const fn device(&self) -> Rect<f64> {
        self.device
    }
}

/// Why a carrier draws geometry that did not go through the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotSnapped {
    /// The grid is not `Direct`, or the rectangle is not finite.
    Grid,
    /// An axis is thinner than one device pixel: its two edges could fit to one boundary, and
    /// the fill would vanish at some phases and show at others.
    Thin,
    /// A curve, an oblique line or a path: no edge parallel to an axis.
    Shape,
}

/// How far short of one device pixel an axis can be and still fit as one (ADR-0425 §5).
///
/// A width made whole by `resolve_stroke_width` and drawn as the difference of two edges
/// (`bottom - (bottom - width)`, a line's `centre ± width / 2`) can land a last bit below its
/// pixels. Far below the tie's reach: such an axis fits to no pixel only when its near edge
/// lies within this slack of the reach's turning point, which [`GpuStateStack::fit_edges`]
/// refuses as thin.
const THIN_SLACK: f64 = 1.0 / 1_048_576.0;

/// The image of `rect` under `ctm` with each edge on its device boundary, and the scale of each
/// axis, by the rule and with the refusals of [`GpuStateStack::fit_edges`]: for a reader that
/// tells where a rectangle is drawn and draws none.
pub(crate) fn device_edges(
    ctm: &Ctm,
    rect: Rect<f64>,
) -> Result<([f64; 2], Rect<f64>), NotSnapped> {
    let Some(frame) = ctm.pixel_frame() else {
        return Err(NotSnapped::Grid);
    };
    if !rect.is_finite() {
        return Err(NotSnapped::Grid);
    }
    let [sx, sy] = frame.scale();
    if sx * rect.width() < 1.0 - THIN_SLACK || sy * rect.height() < 1.0 - THIN_SLACK {
        return Err(NotSnapped::Thin);
    }
    let device = Rect::from_ltrb(
        frame.fit(0, rect.left()),
        frame.fit(1, rect.top()),
        frame.fit(0, rect.right()),
        frame.fit(1, rect.bottom()),
    );
    if device.width() < 1.0 || device.height() < 1.0 {
        return Err(NotSnapped::Thin);
    }
    Ok((frame.scale(), device))
}

impl GpuStateStack {
    /// `rect` with each edge on its device boundary (ADR-0425 §1): the nearest boundary, ties
    /// within `TIE_REACH` below a half upward, edges and not sizes, so rectangles that abut
    /// before fitting still abut after it. `Err(Grid)` off a `Direct` grid or for a rectangle
    /// that is not finite, `Err(Thin)` when an axis covers less than one device pixel, by more
    /// than [`THIN_SLACK`].
    pub(crate) fn fit_edges(&self, rect: Rect<f64>) -> Result<GridRect, NotSnapped> {
        let (scale, device) = device_edges(&self.ctm, rect)?;
        Ok(self.fitted(scale, device))
    }

    /// A ring or a stroke's ink: every edge of both rectangles as content (ADR-0425 §4), so
    /// the inner edge lands where a fill at that coordinate lands. A side that has a width and
    /// whose two edges land on one boundary takes one device pixel inward, so a ring with a
    /// width covers at least one device pixel on every such side. `Err(Grid)` off a `Direct`
    /// grid or for a rectangle that is not finite; `Err(Shape)` when `inner` is not inside
    /// `outer` on every side; `Err(Thin)` when the outer rectangle, or the inner one after a
    /// side took its pixel, has less than one device pixel on an axis.
    pub(crate) fn fit_ring(
        &self,
        outer: Rect<f64>,
        inner: Rect<f64>,
    ) -> Result<(GridRect, GridRect), NotSnapped> {
        let Some(frame) = self.ctm.pixel_frame() else {
            return Err(NotSnapped::Grid);
        };
        if !(outer.is_finite() && inner.is_finite()) {
            return Err(NotSnapped::Grid);
        }
        if !(inner.left() >= outer.left()
            && inner.top() >= outer.top()
            && inner.right() <= outer.right()
            && inner.bottom() <= outer.bottom()
            && inner.left() <= inner.right()
            && inner.top() <= inner.bottom())
        {
            return Err(NotSnapped::Shape);
        }
        let fitted_outer = [
            frame.fit(0, outer.left()),
            frame.fit(1, outer.top()),
            frame.fit(0, outer.right()),
            frame.fit(1, outer.bottom()),
        ];
        let mut fitted_inner = [
            frame.fit(0, inner.left()),
            frame.fit(1, inner.top()),
            frame.fit(0, inner.right()),
            frame.fit(1, inner.bottom()),
        ];
        // Left and top move inward by +1, right and bottom by -1.
        let widths = [
            inner.left() - outer.left(),
            inner.top() - outer.top(),
            outer.right() - inner.right(),
            outer.bottom() - inner.bottom(),
        ];
        for (side, inward) in [1.0, 1.0, -1.0, -1.0].into_iter().enumerate() {
            if widths[side] > 0.0 && fitted_inner[side] == fitted_outer[side] {
                fitted_inner[side] += inward;
            }
        }
        let [outer_left, outer_top, outer_right, outer_bottom] = fitted_outer;
        let [inner_left, inner_top, inner_right, inner_bottom] = fitted_inner;
        if outer_right - outer_left < 1.0
            || outer_bottom - outer_top < 1.0
            || inner_right < inner_left
            || inner_bottom < inner_top
        {
            return Err(NotSnapped::Thin);
        }
        let scale = frame.scale();
        Ok((
            self.fitted(
                scale,
                Rect::from_ltrb(outer_left, outer_top, outer_right, outer_bottom),
            ),
            self.fitted(
                scale,
                Rect::from_ltrb(inner_left, inner_top, inner_right, inner_bottom),
            ),
        ))
    }

    /// A hairline from `from` to `to`, parallel to an axis: the one device row or column that
    /// holds its centre line (ADR-0425 §4), whose two edges fit from half a device pixel on
    /// each side of the centre, and along the line its ends fitted as edges, each moved out by
    /// `cap` device pixels first. `Err(Shape)` for an oblique line, `Err(Grid)` off a `Direct`
    /// grid or for a coordinate that is not finite, `Err(Thin)` when the line covers less than
    /// one device pixel along its axis.
    pub(crate) fn fit_hairline(
        &self,
        from: Point<f64>,
        to: Point<f64>,
        cap: f64,
    ) -> Result<GridRect, NotSnapped> {
        let along = if from.y == to.y {
            0
        } else if from.x == to.x {
            1
        } else {
            return Err(NotSnapped::Shape);
        };
        let Some(frame) = self.ctm.pixel_frame() else {
            return Err(NotSnapped::Grid);
        };
        if ![from.x, from.y, to.x, to.y, cap]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err(NotSnapped::Grid);
        }
        let across = 1 - along;
        let scale = frame.scale();
        let ([start, end], centre) = if along == 0 {
            ([from.x.min(to.x), from.x.max(to.x)], from.y)
        } else {
            ([from.y.min(to.y), from.y.max(to.y)], from.x)
        };
        // A device distance `d` on an axis is `d / scale` in the local units `fit` reads.
        let ends = [
            frame.fit(along, start - cap / scale[along]),
            frame.fit(along, end + cap / scale[along]),
        ];
        if ends[1] - ends[0] < 1.0 {
            return Err(NotSnapped::Thin);
        }
        let near = frame.fit(across, centre - 0.5 / scale[across]);
        let band = [near, near + 1.0];
        let device = if along == 0 {
            Rect::from_ltrb(ends[0], band[0], ends[1], band[1])
        } else {
            Rect::from_ltrb(band[0], ends[0], band[1], ends[1])
        };
        Ok(self.fitted(scale, device))
    }

    /// The fitted rectangle whose device image is `device`, every edge a whole pixel, under
    /// the drawing transform of the frame whose device scale is `scale`.
    fn fitted(&self, scale: [f64; 2], device: Rect<f64>) -> GridRect {
        let [sx, sy] = scale;
        let draw = self.ctm.draw();
        let (tx, ty) = (draw.w_axis.x, draw.w_axis.y);
        let local = Rect::from_ltrb(
            (device.left() - tx) / sx,
            (device.top() - ty) / sy,
            (device.right() - tx) / sx,
            (device.bottom() - ty) / sy,
        );
        GridRect { local, device }
    }

    /// A bound, under every grid: the bounding box of `rect`'s corners under the drawing
    /// transform, floor of the minimum and ceiling of the maximum. Conservative under a
    /// rotation, where the box around a rotated box is larger than the box.
    ///
    /// The corners are read at the `f32` step geometry is packed at: under a scale of 1.1 an
    /// edge at 100 is 110.00000000000001 in `f64`, and covers no pixel past column 109.
    pub(crate) fn fit_cover(&self, rect: Rect<f64>) -> Rect<DeviceCoord> {
        let draw = self.ctm.draw();
        let corners = [
            (rect.left(), rect.top()),
            (rect.right(), rect.top()),
            (rect.right(), rect.bottom()),
            (rect.left(), rect.bottom()),
        ]
        .map(|(x, y)| {
            draw.transform_point3(glam::dvec3(x, y, 0.0))
                .as_vec3()
                .as_dvec3()
        });
        let fold = |pick: fn(&glam::DVec3) -> f64, start: f64, join: fn(f64, f64) -> f64| {
            corners.iter().map(pick).fold(start, join)
        };
        Rect::from_min_max(
            Point::new(
                DeviceCoord::from_raw(fold(|c| c.x, f64::INFINITY, f64::min).floor()),
                DeviceCoord::from_raw(fold(|c| c.y, f64::INFINITY, f64::min).floor()),
            ),
            Point::new(
                DeviceCoord::from_raw(fold(|c| c.x, f64::NEG_INFINITY, f64::max).ceil()),
                DeviceCoord::from_raw(fold(|c| c.y, f64::NEG_INFINITY, f64::max).ceil()),
            ),
        )
    }
}
