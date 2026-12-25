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
    },
}
