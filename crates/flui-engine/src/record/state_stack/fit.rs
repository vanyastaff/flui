//! The one way a rectangle reaches the device grid (ADR-0425 §4).
//!
//! A pipeline that bakes a rectangle parallel to the axes takes a [`Fitted`], and only
//! [`GpuStateStack::fit_edges`] makes one, so no such pipeline can draw a rectangle that skipped
//! the grid. A pipeline that draws between pixels takes the [`NotSnapped`] that sent the draw
//! there. A bound that must never lose a partly covered pixel goes through
//! [`GpuStateStack::fit_cover`].

use flui_foundation::geometry::{DeviceCoord, Point, Rect};

use super::GpuStateStack;

/// A rectangle on the grid, which only a `Direct` grid yields. `device` is its image, on pixel
/// boundaries; `local` is the rectangle the drawing transform maps onto `device`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fitted {
    local: Rect<f64>,
    device: Rect<f64>,
}

impl Fitted {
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

impl GpuStateStack {
    /// `rect` with each edge on its device boundary (ADR-0425 §1): the nearest boundary, ties
    /// within `TIE_REACH` below a half upward, edges and not sizes, so rectangles that abut
    /// before fitting still abut after it. `Err(Grid)` off a `Direct` grid or for a rectangle
    /// that is not finite, `Err(Thin)` when an axis covers less than one device pixel.
    pub(crate) fn fit_edges(&self, rect: Rect<f64>) -> Result<Fitted, NotSnapped> {
        let Some(frame) = self.ctm.pixel_frame() else {
            return Err(NotSnapped::Grid);
        };
        if !rect.is_finite() {
            return Err(NotSnapped::Grid);
        }
        let [sx, sy] = frame.scale();
        if sx * rect.width() < 1.0 || sy * rect.height() < 1.0 {
            return Err(NotSnapped::Thin);
        }
        let device = Rect::from_ltrb(
            frame.fit(0, rect.left()),
            frame.fit(1, rect.top()),
            frame.fit(0, rect.right()),
            frame.fit(1, rect.bottom()),
        );
        let draw = self.ctm.draw();
        let (tx, ty) = (draw.w_axis.x, draw.w_axis.y);
        let local = Rect::from_ltrb(
            (device.left() - tx) / sx,
            (device.top() - ty) / sy,
            (device.right() - tx) / sx,
            (device.bottom() - ty) / sy,
        );
        Ok(Fitted { local, device })
    }

    /// A bound, under every grid: the `f64` bounding box of `rect`'s corners under the drawing
    /// transform, floor of the minimum and ceiling of the maximum. Conservative under a
    /// rotation, where the box around a rotated box is larger than the box.
    pub(crate) fn fit_cover(&self, rect: Rect<f64>) -> Rect<DeviceCoord> {
        let draw = self.ctm.draw();
        let corners = [
            (rect.left(), rect.top()),
            (rect.right(), rect.top()),
            (rect.right(), rect.bottom()),
            (rect.left(), rect.bottom()),
        ]
        .map(|(x, y)| draw.transform_point3(glam::dvec3(x, y, 0.0)));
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
