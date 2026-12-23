//! A decoration painted by the object that carries it: the decorated boxes, the container and the
//! table's rows.

use flui_foundation::Arity;
use flui_foundation::geometry::Rect;
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};
use flui_rendering::context::PaintContext;

/// Paints `decoration` into `rect`, bounded where it stays in it: a box out of view then costs
/// its rect.
pub(crate) fn paint_decoration<A: Arity>(
    ctx: &mut PaintContext<'_, A>,
    decoration: &BoxDecoration,
    rect: Rect,
    options: DecorationPaintOptions,
) {
    let ratio = ctx.device_pixel_ratio();
    match decoration.ink_bounds(rect, ratio) {
        Some(ink) => ctx.draw_within(ink, |canvas| {
            decoration.paint(canvas, rect, ratio, options);
        }),
        None => decoration.paint(ctx.canvas(), rect, ratio, options),
    }
}
