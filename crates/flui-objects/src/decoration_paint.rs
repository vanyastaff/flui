//! A decoration painted by the object that carries it: the decorated boxes, the container and the
//! table's rows.

use std::borrow::Cow;
use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::{Arity, Single};
use flui_painting::Canvas;
use flui_painting::styling::{BoxDecoration, Color, DecorationPaintOptions, FillAndBorder};
use flui_rendering::context::PaintContext;

use crate::decoration_position::DecorationPosition;

/// Compact storage for a [`BoxDecoration`]: solid-color and empty rectangular
/// decorations (`ColoredBox` and plain `BoxDecoration::new()`) live inline in
/// 24 bytes with zero heap allocation, while richer decorations share one
/// `Arc<BoxDecoration>` instead of embedding 312 bytes inline.
#[derive(Debug, Clone)]
pub(crate) enum StoredDecoration {
    ColorOnly(Option<Color>),
    Full(Arc<BoxDecoration>),
}

const _: () = assert!(std::mem::size_of::<StoredDecoration>() <= 24);
const _: () = assert!(std::mem::size_of::<Option<StoredDecoration>>() <= 24);

impl PartialEq for StoredDecoration {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::ColorOnly(a), Self::ColorOnly(b)) => a == b,
            (Self::Full(a), Self::Full(b)) => Arc::ptr_eq(a, b) || a == b,
            (Self::ColorOnly(c), Self::Full(full)) | (Self::Full(full), Self::ColorOnly(c)) => {
                full.as_color_only() == Some(*c)
            }
        }
    }
}

impl From<BoxDecoration> for StoredDecoration {
    fn from(decoration: BoxDecoration) -> Self {
        match decoration.as_color_only() {
            Some(color) => Self::ColorOnly(color),
            None => Self::Full(Arc::new(decoration)),
        }
    }
}

impl StoredDecoration {
    pub(crate) fn to_cow(&self) -> Cow<'_, BoxDecoration> {
        static EMPTY: BoxDecoration = BoxDecoration::new();
        match self {
            Self::ColorOnly(None) => Cow::Borrowed(&EMPTY),
            Self::ColorOnly(Some(color)) => Cow::Owned(BoxDecoration::with_color(*color)),
            Self::Full(full) => Cow::Borrowed(full),
        }
    }

    pub(crate) fn with_fill_and_border(
        self,
        fill: Color,
        border: Option<flui_painting::styling::Border>,
    ) -> Self {
        match self {
            Self::ColorOnly(_) if border.is_none() => Self::ColorOnly(Some(fill)),
            Self::ColorOnly(_) => Self::from(BoxDecoration::with_color(fill).set_border(border)),
            Self::Full(mut arc) => {
                let updated = Arc::make_mut(&mut arc)
                    .clone()
                    .set_color(Some(fill))
                    .set_border(border);
                Self::from(updated)
            }
        }
    }

    pub(crate) fn hit_test(&self, rect: Rect, at: Offset) -> bool {
        match self {
            Self::ColorOnly(_) => rect.contains(Point::new(at.dx, at.dy)),
            Self::Full(full) => full.hit_test(rect, at),
        }
    }

    pub(crate) fn paint<A: Arity>(
        &self,
        ctx: &mut PaintContext<'_, A>,
        parts: Option<&FillAndBorder>,
        rect: Rect,
        options: DecorationPaintOptions,
    ) {
        match self {
            Self::ColorOnly(color) => {
                let stack_dec = match color {
                    Some(c) => BoxDecoration::with_color(*c),
                    None => BoxDecoration::new(),
                };
                paint_decoration(ctx, &stack_dec, parts, rect, options);
            }
            Self::Full(full) => paint_decoration(ctx, full, parts, rect, options),
        }
    }

    pub(crate) fn paint_around_child(
        &self,
        ctx: &mut PaintContext<'_, Single>,
        parts: Option<&FillAndBorder>,
        position: DecorationPosition,
        options: DecorationPaintOptions,
    ) {
        let rect = decorated(ctx.size());
        if position == DecorationPosition::Foreground {
            ctx.paint_child();
        }
        self.paint(ctx, parts, rect, options);
        if position == DecorationPosition::Background {
            ctx.paint_child();
        }
    }
}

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

#[cfg(test)]
mod tests {
    use flui_painting::BoxShape;
    use flui_painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration, Color};

    use super::StoredDecoration;

    #[test]
    fn color_only_decorations_stay_inline_while_rich_decorations_arc_share() {
        let empty = StoredDecoration::from(BoxDecoration::new());
        assert!(matches!(empty, StoredDecoration::ColorOnly(None)));
        assert_eq!(*empty.to_cow(), BoxDecoration::new());

        let solid = StoredDecoration::from(BoxDecoration::with_color(Color::RED));
        assert!(matches!(solid, StoredDecoration::ColorOnly(Some(c)) if c == Color::RED));
        assert_eq!(*solid.to_cow(), BoxDecoration::with_color(Color::RED));

        let circle = StoredDecoration::from(
            BoxDecoration::with_color(Color::RED).set_shape(BoxShape::Circle),
        );
        assert!(matches!(circle, StoredDecoration::Full(_)));
        assert_ne!(solid, circle);

        let bordered =
            StoredDecoration::from(BoxDecoration::with_color(Color::BLUE).set_border(Some(
                Border::all(BorderSide::new(Color::BLACK, 1.0, BorderStyle::Solid)),
            )));
        let cloned = bordered.clone();
        assert_eq!(bordered, cloned);
        let stripped = bordered.with_fill_and_border(Color::RED, None);
        assert_eq!(stripped, solid);
    }
}
