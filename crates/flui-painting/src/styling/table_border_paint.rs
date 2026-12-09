//! [`TableBorder::paint`] draws a table's border around and inside its
//! cell grid.
//!
//! Paint order: interior vertical lines
//! (`vertical_inside`, one column per entry in `columns`), then interior
//! horizontal lines (`horizontal_inside`, one row per entry in `rows`), then
//! the outer border (`top`/`right`/`bottom`/`left`) — painted last so it sits
//! on top of the interior grid lines.
//!
//! [`TableBorder::border_radius`] rounds the outer border when it is uniform or its painted
//! sides share one colour: the corners are handed to the box decoration's border painter as
//! an [`RRect`], which rounds those two cases and ignores the radius on the four-edge path.

use crate::{paint::Paint, styling::TableBorder};
use flui_foundation::geometry::{DevicePixelRatio, Point, RRect, Rect, resolve_stroke_width};

use super::box_decoration_paint::paint_border;
use crate::canvas::Canvas;

impl TableBorder {
    /// Paints this border around `rect`, with interior lines at the given `rows`
    /// (vertical offsets between rows, relative to `rect.min.y`) and `columns`
    /// (horizontal offsets between columns, relative to `rect.min.x`).
    ///
    /// `rows`/`columns` hold only the INTERIOR boundaries — a 2-row table passes
    /// one entry in `rows` (the line between row 0 and row 1), not the table's
    /// top/bottom edges (those are `border.top`/`border.bottom`).
    ///
    /// Every width is resolved at `ratio` (ADR-0425 §5): an interior line is a line parallel
    /// to an axis with butt caps, so the engine fits its ink to a whole number of device
    /// pixels, one at 1.25, 1.5 and 1.75 for a line of one logical pixel.
    pub fn paint(
        &self,
        canvas: &mut Canvas,
        rect: Rect<f64>,
        rows: &[f64],
        columns: &[f64],
        ratio: DevicePixelRatio,
    ) {
        let border = self;
        if border.vertical_inside.style.is_solid() {
            let width = resolve_stroke_width(border.vertical_inside.width, ratio);
            let paint = Paint::stroke(border.vertical_inside.color, width.get());
            for &x in columns {
                canvas.draw_line(
                    Point::new(rect.min.x + x, rect.min.y),
                    Point::new(rect.min.x + x, rect.max.y),
                    &paint,
                );
            }
        }

        if border.horizontal_inside.style.is_solid() {
            let width = resolve_stroke_width(border.horizontal_inside.width, ratio);
            let paint = Paint::stroke(border.horizontal_inside.color, width.get());
            for &y in rows {
                canvas.draw_line(
                    Point::new(rect.min.x, rect.min.y + y),
                    Point::new(rect.max.x, rect.min.y + y),
                    &paint,
                );
            }
        }

        // Outer border painted last (on top of the interior grid). Its corners
        // come from `border.border_radius` (square when zero).
        let outer_rrect = RRect::from_rect_and_corners(
            rect,
            border.border_radius.top_left,
            border.border_radius.top_right,
            border.border_radius.bottom_right,
            border.border_radius.bottom_left,
        );
        paint_border(
            canvas,
            rect,
            Some(outer_rrect),
            &border.outer_border().resolve(ratio),
        );
    }
}
