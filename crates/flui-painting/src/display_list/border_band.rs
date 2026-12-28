//! What [`DrawOp::Border`](super::DrawOp::Border) draws: a band whose four sides have a width and
//! a colour of their own.

use flui_foundation::geometry::{EdgeInsets, RRect, Radius, Rect};

use super::box_shadow::EdgePlacement;
use crate::styling::Color;

/// The band of a border whose sides differ in width or colour (ADR-0559).
///
/// A border records one where a ring of one colour or a rectangle for each side does not draw it:
/// where sides of two colours meet or stand under a radius, and about a circle.
///
/// It covers `outer` less a hole: `outer` moved in by the width of each side, each corner's radii
/// shrunk by the widths beside it. A corner shrunk to nothing on an axis is square, one longer than
/// a side of the hole keeps its arc and is cut by that side, and a hole without area leaves the
/// whole of `outer`.
///
/// A point has the colour of the side it is least deep in, where its depth is its distance from
/// that side of `outer` over the side's width. Two sides therefore meet along the line from the
/// corner of `outer` through the corner of the hole, drawn on past it where the corner is round. A
/// side without a width has no part of the band. The colours of two sides are mixed over the pixel
/// their joint crosses, so nothing under a border shows through it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct BorderBand {
    /// The edge the band ends at outside.
    pub outer: RRect,
    /// The width of each side; one below zero is none.
    pub widths: EdgeInsets,
    /// The colours of the left, the top, the right and the bottom side.
    pub colors: [Color; 4],
    /// Where a renderer puts the edges: on the device grid for a box, as recorded about a circle of one colour,
    /// whose fill is drawn where it stands (ADR-0425 §4).
    pub edges: EdgePlacement,
}

impl BorderBand {
    /// The band inside `outer`, fitted to the device grid.
    #[must_use]
    pub const fn new(outer: RRect, widths: EdgeInsets, colors: [Color; 4]) -> Self {
        Self {
            outer,
            widths,
            colors,
            edges: EdgePlacement::DeviceGrid,
        }
    }

    /// The widths as they are drawn: none below zero.
    #[must_use]
    pub fn drawn_widths(&self) -> EdgeInsets {
        let EdgeInsets {
            top,
            right,
            bottom,
            left,
        } = self.widths;
        EdgeInsets::new(top.max(0.0), right.max(0.0), bottom.max(0.0), left.max(0.0))
    }

    /// What the widths leave of `outer`: moved in by each side, a corner's radii shrunk by the sides
    /// beside it, square where that leaves nothing on an axis. `None` where no area is left, and
    /// the band is the whole of `outer`.
    #[must_use]
    pub fn hole(&self) -> Option<RRect> {
        let EdgeInsets {
            top,
            right,
            bottom,
            left,
        } = self.drawn_widths();
        let RRect {
            rect,
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        } = self.outer;
        let hole = Rect::from_ltrb(
            rect.left() + left,
            rect.top() + top,
            rect.right() - right,
            rect.bottom() - bottom,
        );
        let within = |radius: Radius<f64>, x: f64, y: f64| {
            if radius.x > x && radius.y > y {
                Radius::new(radius.x - x, radius.y - y)
            } else {
                Radius::ZERO
            }
        };
        (hole.width() > 0.0 && hole.height() > 0.0).then(|| {
            RRect::from_rect_and_corners(
                hole,
                within(top_left, left, top),
                within(top_right, right, top),
                within(bottom_right, right, bottom),
                within(bottom_left, left, bottom),
            )
        })
    }

    pub(crate) fn is_finite(&self) -> bool {
        let EdgeInsets {
            top,
            right,
            bottom,
            left,
        } = self.widths;
        self.outer.is_finite() && [left, top, right, bottom].iter().all(|w| w.is_finite())
    }
}
