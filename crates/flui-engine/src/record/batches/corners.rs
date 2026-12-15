//! Which instance a rounded box fill takes: its corners read as circular arcs
//! (`RectInstance`), elliptical arcs (`EllipticalRectInstance`) or `n = 4`
//! superellipse corners, and which rounded-rectangle paths `draw_path` sends
//! to that route without building their curves.

use flui_foundation::geometry::{Radius, Rect};

/// The corners of a rounded box the instanced SDFs draw, in its local units,
/// each `[top_left, top_right, bottom_right, bottom_left]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BoxCorners {
    /// Every corner circular and at most half the shorter side: one radius a
    /// corner, drawn by `RectInstance`, whose `sdRoundedBox` picks the corner
    /// of a point by its quadrant.
    Circular([f32; 4]),
    /// Some corner elliptical or longer than half the shorter side: drawn by
    /// `EllipticalRectInstance`, which reads every corner's radius box. The
    /// radii stay `f64` until they are scaled to the instance's units, where
    /// each is at most its side and so as representable as the bounds.
    Elliptical {
        /// The horizontal semi-axis of each corner.
        x: [f64; 4],
        /// The vertical semi-axis of each corner.
        y: [f64; 4],
    },
}

impl BoxCorners {
    /// The corners of the box `bounds` whose `radii` already fit it, as
    /// `RRect::normalized` leaves them. A corner zero on either axis is
    /// square, as `RRect::contains` reads it and `Path` draws it.
    #[must_use]
    pub(crate) fn of_normalized(bounds: Rect<f64>, radii: [Radius<f64>; 4]) -> Self {
        /// The relative slack within which a circular radius is half the
        /// shorter side: the rounding of `RRect::normalized`'s factor, which
        /// fits a pill's radii to exactly half its height.
        const HALF_SIDE_SLACK: f64 = 1e-9;
        let radii = radii.map(|radius| {
            if radius.x > 0.0 && radius.y > 0.0 {
                radius
            } else {
                Radius::ZERO
            }
        });
        let half = bounds.width().min(bounds.height()) * 0.5;
        let circular = radii
            .into_iter()
            .all(|radius| radius.x == radius.y && radius.x <= half + half * HALF_SIDE_SLACK);
        if circular {
            Self::Circular(radii.map(|radius| radius.x as f32))
        } else {
            Self::Elliptical {
                x: radii.map(|radius| radius.x),
                y: radii.map(|radius| radius.y),
            }
        }
    }

    /// The corners of the box `bounds` whose `radii` a path draws as they
    /// are given: each finite and non-negative, a corner zero on one axis
    /// zero on both, and the two radii along each side no longer than it, so
    /// that fitting them changes nothing. `None` for any other box, whose
    /// curves only the path holds. `flui_painting`'s `ShapeHint::may_defer`
    /// leaves exactly these rounded rectangles unbuilt.
    #[must_use]
    pub(crate) fn of_unbuilt(bounds: Rect<f64>, radii: [Radius<f64>; 4]) -> Option<Self> {
        let [top_left, top_right, bottom_right, bottom_left] = radii;
        let (width, height) = (bounds.width(), bounds.height());
        let fits = bounds.is_finite()
            && width > 0.0
            && height > 0.0
            && radii.into_iter().all(|radius| {
                radius.x.is_finite()
                    && radius.y.is_finite()
                    && radius.x >= 0.0
                    && radius.y >= 0.0
                    && (radius.x > 0.0) == (radius.y > 0.0)
            })
            && top_left.x + top_right.x <= width
            && bottom_left.x + bottom_right.x <= width
            && top_left.y + bottom_left.y <= height
            && top_right.y + bottom_right.y <= height;
        fits.then(|| Self::of_normalized(bounds, radii))
    }
}

/// The corners an instanced rounded box fill bends.
#[derive(Debug, Clone, Copy)]
pub(super) enum FillCorners {
    /// Circular or elliptical arcs.
    Arcs(BoxCorners),
    /// `n = 4` superellipse corners of these circular radii.
    Superellipse([f32; 4]),
}
