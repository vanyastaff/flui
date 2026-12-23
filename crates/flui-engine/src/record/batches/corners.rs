//! Which instance a rounded box fill takes: its corners read as circular arcs
//! (`RectInstance`), elliptical arcs (`EllipticalRectInstance`) or `n = 4`
//! superellipse corners.

use flui_foundation::geometry::{Radius, Rect};

use crate::record::instancing::widest_circular_corner;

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
        let radii = radii.map(|radius| {
            if radius.x > 0.0 && radius.y > 0.0 {
                radius
            } else {
                Radius::ZERO
            }
        });
        let widest = widest_circular_corner(bounds);
        let circular = radii
            .into_iter()
            .all(|radius| radius.x == radius.y && radius.x <= widest);
        if circular {
            Self::Circular(radii.map(|radius| radius.x as f32))
        } else {
            Self::Elliptical {
                x: radii.map(|radius| radius.x),
                y: radii.map(|radius| radius.y),
            }
        }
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
