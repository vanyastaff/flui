//! [`TableBorder::paint`] draws a table's border around and inside its
//! cell grid.
//!
//! Paint order: interior vertical lines
//! (`vertical_inside`, one column per entry in `columns`), then interior
//! horizontal lines (`horizontal_inside`, one row per entry in `rows`), then
//! the outer border (`top`/`right`/`bottom`/`left`) — painted last so it sits
//! on top of the interior grid lines.
//!
//! [`TableBorder::border_radius`] rounds the outer border: the corners are handed to the box
//! decoration's border painter as a fitted rounded rect.

use crate::{
    paint::Paint,
    styling::{BorderSide, TableBorder},
};
use flui_foundation::geometry::{DevicePixelRatio, Point, Rect, resolve_stroke_width};

use super::box_decoration_paint::{fitted_rrect, paint_border};
use super::broken_border::{LineEnd, broken, draw_broken_line};
use crate::canvas::Canvas;

impl TableBorder {
    /// Paints this border around `rect`, with interior lines at the given `rows`
    /// (vertical offsets between rows, relative to `rect.min.y`) and `columns`
    /// (horizontal offsets between columns, relative to `rect.min.x`).
    ///
    /// `rows`/`columns` hold only the INTERIOR boundaries: a 2-row table passes
    /// one entry in `rows` (the line between row 0 and row 1), not the table's
    /// top/bottom edges (those are `border.top`/`border.bottom`).
    /// An edge past which another table goes on with the grid is an interior boundary too.
    ///
    /// A line between rows runs from the inner edge of the left side to that of the right one, so
    /// the half of it that lies in a neighbouring table crosses no outer side of that table.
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
        let outer = border.outer_border().resolve(ratio);
        if !border.vertical_inside.style.is_none() {
            let width = resolve_stroke_width(border.vertical_inside.width, ratio);
            let paint = interior(border.vertical_inside, width.get(), rect.height());
            for &x in columns {
                draw_broken_line(
                    canvas,
                    Point::new(rect.min.x + x, rect.min.y),
                    Point::new(rect.min.x + x, rect.max.y),
                    &paint,
                );
            }
        }

        if !border.horizontal_inside.style.is_none() {
            let width = resolve_stroke_width(border.horizontal_inside.width, ratio);
            let left = rect.min.x + outer.left.inside();
            let right = rect.max.x - outer.right.inside();
            let paint = interior(border.horizontal_inside, width.get(), right - left);
            // The sides of a table narrower than both of them leave the line no room.
            for &y in rows.iter().filter(|_| left < right) {
                draw_broken_line(
                    canvas,
                    Point::new(left, rect.min.y + y),
                    Point::new(right, rect.min.y + y),
                    &paint,
                );
            }
        }

        // Outer border painted last (on top of the interior grid). Its corners
        // come from `border.border_radius` (square when zero).
        let outer_rrect = fitted_rrect(rect, border.border_radius);
        paint_border(canvas, rect, Some(outer_rrect), &outer, None);
    }
}

/// The paint of a line `length` long between two cells. A broken one ends half way through a gap, so
/// one of a table that goes on past this rect goes on in step.
fn interior(side: BorderSide, width: f64, length: f64) -> Paint {
    broken(
        Paint::stroke(side.color, width),
        side.style,
        length,
        [LineEnd::HalfGap; 2],
    )
}
