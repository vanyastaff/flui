//! The shape a path was made as, for the routes that draw and clip it as
//! that shape.

use flui_foundation::geometry::{RRect, RSuperellipse, Radius, Rect};
use flui_painting::paint::Path;

/// The one shape a path was made as and still is, by the route the engine
/// has for that shape.
///
/// A path that holds one rectangle, oval, rounded rectangle or rounded
/// superellipse is that shape wherever a frame reads it. A plain fill of it
/// is the shape's own draw wherever the shape has one
/// (`FramePainter::draw_path`): an analytic instance in the single-sample
/// pass of its neighbours, where the path route tessellates the contour into
/// a four-sample pass. A clip to it is the shape's own clip
/// (`FramePainter::clip_path_operation`): one test of a sample against the
/// curve, and none for the pixels of an upright box clear of its corners,
/// where the node of a path walks every flattened edge for every sample of
/// every pixel (`replay::clip_mask::membership_work`).
///
/// Both routes read the shape here, so the fill and the clip of one path end
/// at one edge: on the device grid for a rectangle and for a rounded shape
/// the direct fill draws, where the path stands for the other two
/// (ADR-0425 §4). A `Material` fills and clips by one path, its shape's.
///
/// Flutter probes a path's verbs for the same shapes at both sites
/// (`flutter/flutter@3.50.3`
/// `engine/src/flutter/display_list/dl_builder.cc:1170-1192` for a clip,
/// `engine/src/flutter/impeller/display_list/dl_dispatcher.cc:597-628` for a
/// draw); a [`Path`] keeps the shape its constructor was given, so nothing
/// is probed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PathShape {
    /// A rectangle.
    Rect(Rect<f64>),
    /// A rounded rectangle the direct fill draws: its radii fit its box as
    /// given ([`BoxCorners::of_unbuilt`](crate::record::batches::corners::BoxCorners::of_unbuilt)).
    RRect(RRect),
    /// A rounded superellipse the direct fill draws: each corner circular and
    /// no wider than half the shorter side
    /// ([`is_direct_circular_box`](crate::record::instancing::is_direct_circular_box)).
    RSuperellipse(RSuperellipse),
    /// An oval, by its bounds. No edge of it lies along an axis, so nothing
    /// of it fits the grid.
    Oval(Rect<f64>),
    /// A rounded rectangle whose radii exceed its box sides (or with no area),
    /// which [`BoxCorners::of_unbuilt`](crate::record::batches::corners::BoxCorners::of_unbuilt)
    /// refuses. The path route fills it from the path's curves, where they
    /// stand, so its clip keeps its bounds as recorded too.
    UnfittedRRect(RRect),
}

impl PathShape {
    /// The shape `path` still is.
    ///
    /// `None` where the path was edited after its constructor, and where the
    /// shape's draw and mask node would not resolve the contour `Path`
    /// builds for it: a rectangle that runs right to left or bottom to top,
    /// a non-finite value, an oval with no area, and a corner radius with
    /// one component zero or negative, which the contour squares while the
    /// node would still fit its other component to the side. `None` as well
    /// for a rounded superellipse the direct fill does not draw, which has
    /// no clip that keeps its bounds. Such a path is drawn and clipped from
    /// its curves.
    pub(crate) fn of(path: &Path) -> Option<Self> {
        use crate::record::{batches::corners::BoxCorners, instancing::is_direct_circular_box};
        let runs_forward = |rect: Rect<f64>| {
            rect.is_finite()
                && rect.width().is_finite()
                && rect.height().is_finite()
                && rect.left() <= rect.right()
                && rect.top() <= rect.bottom()
        };
        let square_or_curved = |corners: [Radius<f64>; 4]| {
            corners.into_iter().all(|corner| {
                corner == Radius::ZERO
                    || (corner.x.is_finite()
                        && corner.y.is_finite()
                        && corner.x > 0.0
                        && corner.y > 0.0)
            })
        };
        if let Some(rect) = path.rect_hint() {
            return runs_forward(rect).then_some(Self::Rect(rect));
        }
        if let Some(rect) = path.oval_hint() {
            return (runs_forward(rect) && rect.width() > 0.0 && rect.height() > 0.0)
                .then_some(Self::Oval(rect));
        }
        if let Some(rrect) = path.rrect_hint() {
            let corners = [
                rrect.top_left,
                rrect.top_right,
                rrect.bottom_right,
                rrect.bottom_left,
            ];
            if !(runs_forward(rrect.rect) && square_or_curved(corners)) {
                return None;
            }
            return Some(
                if BoxCorners::of_unbuilt(rrect.bounding_rect(), corners).is_some() {
                    Self::RRect(rrect)
                } else {
                    Self::UnfittedRRect(rrect)
                },
            );
        }
        let rse = path.rsuperellipse_hint()?;
        let corners = [
            rse.tl_radius(),
            rse.tr_radius(),
            rse.br_radius(),
            rse.bl_radius(),
        ];
        (runs_forward(rse.outer_rect()) && is_direct_circular_box(rse.outer_rect(), corners))
            .then_some(Self::RSuperellipse(rse))
    }

    /// An oval as the rounded rectangle whose corners are its half extents,
    /// the shape its clip link holds.
    pub(crate) fn oval_link(bounds: Rect<f64>) -> RRect {
        RRect::from_rect_elliptical(bounds, bounds.width() * 0.5, bounds.height() * 0.5)
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Offset, Point};

    use super::*;

    const BOUNDS: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 54.0);

    /// Half the shorter side of [`BOUNDS`]: the widest corner the direct
    /// fill draws.
    const HALF: f64 = 22.0;

    fn rrect_with(top_right: Radius<f64>) -> RRect {
        RRect::from_rect_and_corners(
            BOUNDS,
            Radius::circular(4.0),
            top_right,
            Radius::ZERO,
            Radius::circular(14.0),
        )
    }

    fn rsuperellipse_with(top_right: Radius<f64>) -> RSuperellipse {
        RSuperellipse::from_rect_and_corners(
            BOUNDS,
            Radius::circular(4.0),
            top_right,
            Radius::ZERO,
            Radius::circular(14.0),
        )
    }

    /// Every constructor of one shape answers that shape by the route the
    /// engine has for it, read from the path as it stands after a move.
    #[test]
    fn a_path_made_as_one_shape_is_that_shape() {
        let moved_by = Offset::new(6.5, -4.25);
        let moved = BOUNDS.translate_offset(moved_by);
        let no_width = Rect::from_ltrb(12.0, 10.0, 12.0, 54.0);
        let rows: [(&str, Path, PathShape); 18] = [
            (
                "rectangle",
                Path::rectangle(BOUNDS),
                PathShape::Rect(BOUNDS),
            ),
            (
                "rectangle with no width",
                Path::rectangle(no_width),
                PathShape::Rect(no_width),
            ),
            (
                "rounded rectangle with no rounding",
                Path::from_rrect(RRect::from_rect_circular(BOUNDS, 0.0)),
                PathShape::Rect(BOUNDS),
            ),
            (
                "rounded superellipse with no rounding",
                Path::from_rsuperellipse(RSuperellipse::from_rect_circular(BOUNDS, 0.0)),
                PathShape::Rect(BOUNDS),
            ),
            ("oval", Path::oval(BOUNDS), PathShape::Oval(BOUNDS)),
            (
                "circle",
                Path::circle(Point::new(40.0, 30.0), 8.0),
                PathShape::Oval(Rect::from_ltrb(32.0, 22.0, 48.0, 38.0)),
            ),
            (
                "oval moved after it was made",
                Path::oval(BOUNDS).translate(moved_by),
                PathShape::Oval(moved),
            ),
            (
                "rounded rectangle",
                Path::from_rrect(RRect::from_rect_circular(BOUNDS, 9.5)),
                PathShape::RRect(RRect::from_rect_circular(BOUNDS, 9.5)),
            ),
            (
                "rounded rectangle, four circular corners, one of them square",
                Path::from_rrect(rrect_with(Radius::circular(12.0))),
                PathShape::RRect(rrect_with(Radius::circular(12.0))),
            ),
            (
                "rounded rectangle with a corner of half its shorter side",
                Path::from_rrect(rrect_with(Radius::circular(HALF))),
                PathShape::RRect(rrect_with(Radius::circular(HALF))),
            ),
            (
                "rounded rectangle moved after it was made",
                Path::from_rrect(RRect::from_rect_circular(BOUNDS, 12.0)).translate(moved_by),
                PathShape::RRect(RRect::from_rect_circular(moved, 12.0)),
            ),
            (
                "rounded rectangle with an elliptical corner",
                Path::from_rrect(rrect_with(Radius::elliptical(20.0, 9.0))),
                PathShape::RRect(rrect_with(Radius::elliptical(20.0, 9.0))),
            ),
            (
                "rounded rectangle with a corner past half its shorter side whose sides fit",
                Path::from_rrect(rrect_with(Radius::circular(HALF + 0.5))),
                PathShape::RRect(rrect_with(Radius::circular(HALF + 0.5))),
            ),
            (
                "rounded rectangle with elliptical corners whose sum passes a side",
                Path::from_rrect(RRect::from_rect_and_corners(
                    BOUNDS,
                    Radius::elliptical(40.0, 12.0),
                    Radius::elliptical(30.0, 10.0),
                    Radius::elliptical(14.0, 20.0),
                    Radius::elliptical(18.0, 16.0),
                )),
                PathShape::UnfittedRRect(RRect::from_rect_and_corners(
                    BOUNDS,
                    Radius::elliptical(40.0, 12.0),
                    Radius::elliptical(30.0, 10.0),
                    Radius::elliptical(14.0, 20.0),
                    Radius::elliptical(18.0, 16.0),
                )),
            ),
            (
                "rounded rectangle whose radii pass its sides",
                Path::from_rrect(RRect::from_rect_circular(BOUNDS, 80.0)),
                PathShape::UnfittedRRect(RRect::from_rect_circular(BOUNDS, 80.0)),
            ),
            (
                "rounded rectangle with no width",
                Path::from_rrect(RRect::from_rect_circular(no_width, 9.5)),
                PathShape::UnfittedRRect(RRect::from_rect_circular(no_width, 9.5)),
            ),
            (
                "rounded superellipse, four circular corners, one of them square",
                Path::from_rsuperellipse(rsuperellipse_with(Radius::circular(12.0))),
                PathShape::RSuperellipse(rsuperellipse_with(Radius::circular(12.0))),
            ),
            (
                "rounded superellipse with a corner of half its shorter side",
                Path::from_rsuperellipse(rsuperellipse_with(Radius::circular(HALF))),
                PathShape::RSuperellipse(rsuperellipse_with(Radius::circular(HALF))),
            ),
        ];
        for (name, path, shape) in rows {
            assert_eq!(PathShape::of(&path), Some(shape), "{name}");
        }
        assert_eq!(
            PathShape::oval_link(BOUNDS),
            RRect::from_rect_elliptical(BOUNDS, 30.0, 22.0),
            "an oval's link has its half extents for corners"
        );
    }

    /// A path that is no longer one shape, and a shape whose draw or node
    /// would not resolve the contour `Path` builds for it, is drawn and
    /// clipped from its curves.
    #[test]
    fn a_path_its_shape_does_not_describe_stays_a_path() {
        let backwards = Rect::from_ltrb(72.0, 10.0, 12.0, 54.0);
        let upside_down = Rect::from_ltrb(12.0, 54.0, 72.0, 10.0);
        let unbounded = Rect::from_ltrb(12.0, 10.0, f64::INFINITY, 54.0);
        let no_width = Rect::from_ltrb(12.0, 10.0, 12.0, 54.0);
        let mut edited = Path::rectangle(BOUNDS);
        edited.line_to(Point::new(40.0, 60.0));
        let mut two_shapes = Path::from_rrect(RRect::from_rect_circular(BOUNDS, 9.5));
        two_shapes.add_rect(BOUNDS);
        let mut added = Path::new();
        added.add_rect(BOUNDS);
        let rows: [(&str, Path); 24] = [
            ("empty path", Path::new()),
            ("rectangle with a line added", edited),
            ("rounded rectangle with a rectangle added", two_shapes),
            ("rectangle added to an empty path", added),
            (
                "rectangle that runs right to left",
                Path::rectangle(backwards),
            ),
            (
                "rectangle that runs bottom to top",
                Path::rectangle(upside_down),
            ),
            ("rectangle without an end", Path::rectangle(unbounded)),
            ("oval that runs right to left", Path::oval(backwards)),
            ("oval that runs bottom to top", Path::oval(upside_down)),
            ("oval without an end", Path::oval(unbounded)),
            ("oval with no width", Path::oval(no_width)),
            (
                "oval with no height",
                Path::oval(Rect::from_ltrb(12.0, 10.0, 72.0, 10.0)),
            ),
            (
                "rounded rectangle that runs right to left",
                Path::from_rrect(RRect::from_rect_circular(backwards, 9.5)),
            ),
            (
                "rounded rectangle with a corner of no height",
                Path::from_rrect(rrect_with(Radius::elliptical(8.0, 0.0))),
            ),
            (
                "rounded rectangle with a corner of no width",
                Path::from_rrect(rrect_with(Radius::elliptical(0.0, 8.0))),
            ),
            (
                "rounded rectangle with a negative corner",
                Path::from_rrect(rrect_with(Radius::circular(-4.0))),
            ),
            (
                "rounded rectangle with a corner that is not a number",
                Path::from_rrect(rrect_with(Radius::elliptical(f64::NAN, 8.0))),
            ),
            (
                "rounded rectangle with a corner without an end",
                Path::from_rrect(rrect_with(Radius::elliptical(8.0, f64::INFINITY))),
            ),
            (
                "rounded superellipse that runs bottom to top",
                Path::from_rsuperellipse(RSuperellipse::from_rect_circular(upside_down, 9.5)),
            ),
            (
                "rounded superellipse with a corner of no height",
                Path::from_rsuperellipse(rsuperellipse_with(Radius::elliptical(8.0, 0.0))),
            ),
            (
                "rounded superellipse with an elliptical corner",
                Path::from_rsuperellipse(rsuperellipse_with(Radius::elliptical(20.0, 9.0))),
            ),
            (
                "rounded superellipse with a corner past half its shorter side",
                Path::from_rsuperellipse(rsuperellipse_with(Radius::circular(HALF + 0.5))),
            ),
            (
                "rounded superellipse whose radii pass its sides",
                Path::from_rsuperellipse(RSuperellipse::from_rect_circular(BOUNDS, 80.0)),
            ),
            (
                "rounded superellipse with no width",
                Path::from_rsuperellipse(RSuperellipse::from_rect_circular(no_width, 9.5)),
            ),
        ];
        for (name, path) in rows {
            assert_eq!(PathShape::of(&path), None, "{name}");
        }
    }
}
