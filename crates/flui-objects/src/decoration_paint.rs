//! A decoration painted by the object that carries it: the decorated boxes, the container and the
//! table's rows.

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::{Arity, Single};
use flui_painting::Canvas;
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions, FillAndBorder};
use flui_rendering::context::PaintContext;

use crate::decoration_position::DecorationPosition;

/// Paints `decoration` into `rect`, with `parts` in place of its fill and border where there are
/// some, bounded where it stays in it: a box out of view then costs
/// its rect.
pub(crate) fn paint_decoration<A: Arity>(
    ctx: &mut PaintContext<'_, A>,
    decoration: &BoxDecoration,
    parts: Option<&FillAndBorder>,
    rect: Rect,
    options: DecorationPaintOptions,
) {
    let ratio = ctx.device_pixel_ratio();
    let ink = match parts {
        Some(parts) => decoration.ink_bounds_with(parts, rect, ratio),
        None => decoration.ink_bounds(rect, ratio),
    };
    let draw = |canvas: &mut Canvas| match parts {
        Some(parts) => decoration.paint_with(parts, canvas, rect, ratio, options),
        None => decoration.paint(canvas, rect, ratio, options),
    };
    match ink {
        Some(ink) => ctx.draw_within(ink, draw),
        None => draw(ctx.canvas()),
    }
}

/// Paints `decoration` over the box of a node, behind its child or in front of it, with `parts` in
/// place of its fill and border where there are some.
pub(crate) fn paint_around_child(
    ctx: &mut PaintContext<'_, Single>,
    decoration: &BoxDecoration,
    parts: Option<&FillAndBorder>,
    position: DecorationPosition,
    options: DecorationPaintOptions,
) {
    let rect = decorated(ctx.size());
    if position == DecorationPosition::Foreground {
        ctx.paint_child();
    }
    paint_decoration(ctx, decoration, parts, rect, options);
    if position == DecorationPosition::Background {
        ctx.paint_child();
    }
}

/// The rect a box of `size` is decorated and hit in.
pub(crate) fn decorated(size: Size) -> Rect {
    Rect::from_origin_size(Point::ZERO, size)
}
