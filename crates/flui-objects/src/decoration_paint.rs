//! A decoration painted by the object that carries it: the decorated boxes, the container and the
//! table's rows.

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::{Arity, Single};
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};
use flui_rendering::context::PaintContext;

use crate::decoration_position::DecorationPosition;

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

/// Paints `decoration` over the box of a node, behind its child or in front of it.
pub(crate) fn paint_around_child(
    ctx: &mut PaintContext<'_, Single>,
    decoration: &BoxDecoration,
    position: DecorationPosition,
    options: DecorationPaintOptions,
) {
    let rect = decorated(ctx.size());
    if position == DecorationPosition::Foreground {
        ctx.paint_child();
    }
    paint_decoration(ctx, decoration, rect, options);
    if position == DecorationPosition::Background {
        ctx.paint_child();
    }
}

/// The rect a box of `size` is decorated and hit in.
pub(crate) fn decorated(size: Size) -> Rect {
    Rect::from_origin_size(Point::ZERO, size)
}
