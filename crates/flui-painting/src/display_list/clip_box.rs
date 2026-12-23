//! The box a recording's clips leave open, which bounds what its draws can change.

use flui_foundation::geometry::Rect;

use super::DamageExtent;
use super::command::{DrawCommand, DrawOp};
use crate::paint::ClipOp;

/// What the clips and the layers open where an op is recorded leave of the list's space.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ClipBox {
    /// The box around everything they let through; `None` while none bounds it.
    ///
    /// A box, so it says less than the clips do: a rounded or rotated clip counts as the box
    /// around it, and a `Difference` clip, which cuts a hole, as no clip.
    bounds: Option<Rect<f64>>,
    /// How many are open, one that bounds nothing included.
    count: usize,
}

impl ClipBox {
    /// How many clips and layers are open.
    pub(crate) fn count(self) -> usize {
        self.count
    }

    /// Follows `command`: a clip narrows the box to its shape, and a layer to
    /// its bounds, outside which nothing it holds shows (ADR-0102 §6). A shape whose box is not
    /// bounded under its transform leaves it as it is.
    pub(super) fn follow(&mut self, command: DrawCommand<'_>) {
        match command.op {
            DrawOp::ClipRect { .. }
            | DrawOp::ClipRRect { .. }
            | DrawOp::ClipRSuperellipse { .. }
            | DrawOp::ClipPath { .. }
            | DrawOp::SaveLayer { .. } => self.count += 1,
            _ => return,
        }
        let shape = match command.op {
            DrawOp::ClipRect {
                rect,
                clip_op: ClipOp::Intersect,
                ..
            } => *rect,
            DrawOp::ClipRRect {
                rrect,
                clip_op: ClipOp::Intersect,
                ..
            } => command.payload(*rrect).bounding_rect(),
            DrawOp::ClipRSuperellipse {
                rsuperellipse,
                clip_op: ClipOp::Intersect,
                ..
            } => command.payload(*rsuperellipse).outer_rect(),
            DrawOp::ClipPath {
                path,
                clip_op: ClipOp::Intersect,
                ..
            } => command.payload(*path).compute_bounds(),
            DrawOp::SaveLayer {
                bounds: Some(bounds),
                ..
            } => *bounds,
            _ => return,
        };
        if shape.is_empty() {
            // Nothing shows through no area, wherever the transform puts it and whatever is open.
            self.bounds = Some(Rect::ZERO);
            return;
        }
        if let DamageExtent::Bounded { rect, .. } =
            DamageExtent::rect(shape).transformed(command.transform)
        {
            self.bounds = Some(self.bounds.map_or(rect, |open| meet(rect, open)));
        }
    }

    /// What of `extent` can show: the extent itself where it lies in the box, and otherwise one
    /// that covers every pixel both reach. `None` where the clips leave no area open.
    pub(super) fn cut(self, extent: DamageExtent) -> Option<DamageExtent> {
        let Some(open) = self.bounds else {
            return Some(extent);
        };
        if open.is_empty() {
            return None;
        }
        let whole = DamageExtent::rect(open);
        let DamageExtent::Bounded { rect, spread } = extent else {
            return Some(whole);
        };
        let Some(ink) = extent.covering_rect() else {
            return Some(whole);
        };
        if open.contains_rect(&ink) {
            return Some(extent);
        }
        if spread > 0.0 {
            // How far a blur reaches is told in the target's space, where the axes of this one
            // may stand at no right angle: the part of a rect in the box does not tell what the
            // blur of the rest brings into it, nor does a strip what that of one beside it does.
            let kept = open.contains_rect(&rect) && ink.area() < open.area();
            return Some(if kept { extent } else { whole });
        }
        Some(DamageExtent::rect(meet(rect, open)))
    }
}

/// The part of `open` that `ink` shares, and where they share none a strip of `open` along the
/// edge nearest to `ink`, a unit wide.
///
/// A pixel shows ink through a clip when it touches both, though they do not touch each other:
/// an anti-aliased edge covers the part of a pixel it crosses. How large a pixel is here only
/// the transforms outside the list tell. On each axis a pixel that touches two intervals lies
/// over all between them, so it touches this strip whatever its size.
fn meet(ink: Rect<f64>, open: Rect<f64>) -> Rect<f64> {
    let (left, right) = meet_axis((ink.min.x, ink.max.x), (open.min.x, open.max.x));
    let (top, bottom) = meet_axis((ink.min.y, ink.max.y), (open.min.y, open.max.y));
    Rect::from_ltrb(left, top, right, bottom)
}

/// [`meet`] on one axis, each argument the two ends of an interval.
fn meet_axis(ink: (f64, f64), open: (f64, f64)) -> (f64, f64) {
    const STRIP: f64 = 1.0;
    let shared = (ink.0.max(open.0), ink.1.min(open.1));
    if shared.0 < shared.1 {
        shared
    } else if ink.0 >= open.1 {
        ((open.1 - STRIP).max(open.0), open.1)
    } else if ink.1 <= open.0 {
        (open.0, (open.0 + STRIP).min(open.1))
    } else {
        // Ink of no width inside the box.
        shared
    }
}
