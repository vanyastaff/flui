//! What a placement says to a compositor that places popups itself, in the terms of xdg-shell's
//! `xdg_positioner` (ADR-0536 §4).

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};

use super::{Edge, NoFit, PlacementAlignment, PlacementSide, PopupPage};

/// An edge or a corner of a rectangle, or its middle: along each axis `-1` for the left or top,
/// `1` for the right or bottom, `0` for the middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Corner {
    /// Along the horizontal axis.
    pub x: i8,
    /// Along the vertical axis.
    pub y: i8,
}

/// Where a compositor is asked to place a popup, and what it may change where that has no room.
///
/// It holds less than a [`PopupPlacement`](super::PopupPlacement): a fallback on the other axis
/// than the first side's, the choice of the roomiest side for a popup that fits on none, the margin to
/// the edge of the area and the slack before a popup flips back have no counterpart there, and the
/// compositor goes without them.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Positioner {
    /// The popup's size, in logical pixels.
    pub size: Size,
    /// The rectangle it belongs to, in its window's content.
    pub anchor_rect: Rect,
    /// The point of the anchor rectangle the popup hangs from.
    pub anchor: Corner,
    /// The way the popup extends from that point.
    pub gravity: Corner,
    /// How far from the anchor rectangle it stands, on whichever side it ends up.
    pub gap: f64,
    /// Whether it may go to the opposite side, along the horizontal and the vertical axis.
    pub flip: [bool; 2],
    /// Whether it may move, by axis: along the edge it hangs from, and over the anchor under
    /// [`NoFit::Overlap`].
    pub slide: [bool; 2],
    /// Whether it may be cut to the room there is, by axis.
    pub resize: [bool; 2],
}

impl Positioner {
    /// The anchor rectangle and the offset that leave the gap where the parent holds an anchor
    /// rectangle inside `bounds`, as an `xdg_positioner` has it.
    ///
    /// A compositor that flips a popup inverts its anchor and its gravity and leaves the offset as it
    /// is, so a gap told as an offset would push a flipped popup over its anchor. The rectangle
    /// therefore holds the gap on both sides, and the offset only what `bounds` cut off it on the
    /// first one: there the gap is always whole, and a flipped popup misses it where the anchor
    /// lies closer to an edge of `bounds` than the gap.
    #[must_use]
    pub fn anchor_within(&self, bounds: Rect) -> (Rect, Offset<f64>) {
        // Along the edge the popup hangs from the gravity points away from the anchor's corner.
        let away = |anchor: i8, gravity: i8| if anchor == gravity { anchor } else { 0 };
        let along = |low: f64, high: f64, (from, to): (f64, f64), away: i8| {
            let (low, high) = (low.max(from).min(to), high.max(from).min(to));
            let gap = if away == 0 { 0.0 } else { self.gap };
            let (start, end) = ((low - gap).max(from), (high + gap).min(to));
            let held = if away < 0 { low - start } else { end - high };
            (start, end, (gap - held) * f64::from(away))
        };
        let rect = self.anchor_rect;
        let (left, right, dx) = along(
            rect.left(),
            rect.right(),
            (bounds.left(), bounds.right()),
            away(self.anchor.x, self.gravity.x),
        );
        let (top, bottom, dy) = along(
            rect.top(),
            rect.bottom(),
            (bounds.top(), bounds.bottom()),
            away(self.anchor.y, self.gravity.y),
        );
        (
            Rect::from_ltrb(left, top, right, bottom),
            Offset::new(dx, dy),
        )
    }
}

impl PopupPage {
    /// The page as a compositor is asked to place it: on the first side listed, aligned to the
    /// anchor along it, flipped where the opposite side is listed too, and under
    /// [`NoFit::Shrink`] cut to the room there is, or else moved over the anchor.
    #[must_use]
    pub fn positioner(&self) -> Positioner {
        let placement = &self.placement;
        let edge_of = |side| Edge::of(side, self.direction);
        let edge = edge_of(placement.sides[0]);
        let (vertical, away) = match edge {
            Edge::Top => (true, -1),
            Edge::Bottom => (true, 1),
            Edge::Left => (false, -1),
            Edge::Right => (false, 1),
        };
        let flips = placement.sides().map(edge_of).any(|listed| {
            matches!(
                (edge, listed),
                (Edge::Top, Edge::Bottom)
                    | (Edge::Bottom, Edge::Top)
                    | (Edge::Left, Edge::Right)
                    | (Edge::Right, Edge::Left)
            )
        });
        // Beside the anchor a start is its top, whatever way the text reads.
        let starts = if vertical && self.direction == TextDirection::Rtl {
            1
        } else {
            -1
        };
        let along = match placement.alignment {
            PlacementAlignment::Start => starts,
            PlacementAlignment::Center => 0,
            PlacementAlignment::End => -starts,
        };
        let corner = |along: i8| {
            if vertical {
                Corner { x: along, y: away }
            } else {
                Corner { x: away, y: along }
            }
        };
        let resize = placement.no_fit == NoFit::Shrink;
        Positioner {
            size: self.size.get(),
            anchor_rect: self.anchor,
            anchor: corner(along),
            // From the anchor's start corner towards its end, and the other way round.
            gravity: corner(-along),
            gap: placement.gap,
            flip: [flips && !vertical, flips && vertical],
            // A page that keeps its size may cover its anchor: it moves away from the edge too.
            slide: [vertical || !resize, !vertical || !resize],
            resize: [resize; 2],
        }
    }

    /// The side of the anchor a compositor put the page on when it answers
    /// [`positioner`](Self::positioner) with `rect`: the one listed across the anchor from the
    /// first where the page lies past that edge, and the first otherwise, since a page may be
    /// moved over its anchor but starts from there.
    #[must_use]
    pub fn side_at(&self, rect: Rect) -> PlacementSide {
        /// A compositor counts in whole pixels, so a page beside its anchor may reach this far
        /// over it.
        const ROUNDING: f64 = 1.0;
        let edge_of = |side| Edge::of(side, self.direction);
        let first = self.placement.sides[0];
        let (across, past) = match edge_of(first) {
            Edge::Top => (Edge::Bottom, rect.top() - self.anchor.bottom()),
            Edge::Bottom => (Edge::Top, self.anchor.top() - rect.bottom()),
            Edge::Left => (Edge::Right, rect.left() - self.anchor.right()),
            Edge::Right => (Edge::Left, self.anchor.left() - rect.right()),
        };
        let flipped = self.placement.sides().find(|side| edge_of(*side) == across);
        flipped.filter(|_| past > -ROUNDING).unwrap_or(first)
    }
}
