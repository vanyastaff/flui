//! [`BoxShadowSide`], the side of a box's edge a [`DrawOp::BoxShadow`](super::DrawOp::BoxShadow)
//! falls on.

/// The side of its box's edge a shadow falls on.
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an edge has two sides, and a renderer decides both when it lowers the op"
)]
pub enum BoxShadowSide {
    /// Outside: the silhouette, moved by the offset and blurred, is drawn
    /// whole. The part under the box is drawn too, so a translucent fill shows
    /// it.
    ///
    /// The silhouette is the shadow's, any spread already applied to its edges
    /// and radii.
    Outer,
    /// Inside: the silhouette is the box, everything outside it is cut, and the
    /// shadow falls from its edge around a lit hole.
    ///
    /// The silhouette has the corners it is drawn with. One beside a square corner may be longer
    /// than a side of it, and the side cuts its arc: what a border leaves of a corner as tall as
    /// its box. Two curved corners fit the side they share.
    Inset {
        /// How far the hole's edge is moved in from the box's before it is
        /// blurred, in logical pixels.
        spread: f64,
        /// Where a renderer puts the edge that cuts the shadow.
        cut: EdgePlacement,
    },
}

impl BoxShadowSide {
    /// Inside a box whose edges are on the device grid, the hole's edge `spread` in from them.
    #[must_use]
    pub const fn inset(spread: f64) -> Self {
        Self::Inset {
            spread,
            cut: EdgePlacement::DeviceGrid,
        }
    }
}

/// Where a renderer puts the edge of a shape that has to end where another draw's shape does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a shape's edges are fitted to the device grid or they are not"
)]
pub enum EdgePlacement {
    /// On whole device pixels, as the edges of a box and the bounds a shader fills are.
    DeviceGrid,
    /// Where the coordinates put it, between pixels too, as the edge of a circle in one colour is.
    AsRecorded,
}
