use std::any::Any;

use flui::geometry::{Point, Rect, Size};
use flui::painting::paint::{Paint, Path};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(CustomPaint);

/// Draws the two diagonals of its canvas, 4 wide, in `color`.
#[derive(Debug, PartialEq)]
struct Diagonals {
    color: Color,
}

impl CustomPainter for Diagonals {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let stroke = Paint::stroke(self.color, 4.0);
        let canvas = ctx.canvas();
        canvas.draw_line(
            Point::new(0.0, 0.0),
            Point::new(size.width, size.height),
            &stroke,
        );
        canvas.draw_line(
            Point::new(size.width, 0.0),
            Point::new(0.0, size.height),
            &stroke,
        );
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

/// Fills the ellipse of its canvas with `color`.
#[derive(Debug, PartialEq)]
struct Disc {
    color: Color,
}

impl CustomPainter for Disc {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        ctx.canvas().draw_oval(
            Rect::from_ltwh(0.0, 0.0, size.width, size.height),
            &Paint::fill(self.color),
        );
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

/// The path data of a heart, drawn in a box of 24 by 24.
const HEART: &str = "M12 21L4 13A5 5 0 0 1 12 7a5 5 0 0 1 8 6z";

/// Fills an outline drawn in a box of 24 by 24, scaled to its canvas.
#[derive(Debug, PartialEq)]
struct Icon {
    outline: Path,
    color: Color,
}

impl CustomPainter for Icon {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        canvas.save();
        canvas.scale(size.width / 24.0, size.height / 24.0);
        canvas.draw_path(&self.outline, &Paint::fill(self.color));
        canvas.restore();
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

/// A box 48 by 48 with a margin of 16 on each side, the child the painters draw around.
fn child() -> Padding {
    Padding::all(16.0).child(stage::subject())
}

pub(super) const PAGE: Page = Page {
    slug: "custom-paint",
    title: "CustomPaint",
    summary: "Gives a painter the canvas behind its child, and another the canvas in front.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "No child: the canvas is the size asked for, 96 by 64",
            build: || {
                stage::left(
                    CustomPaint::new()
                        .size(Size::new(96.0, 64.0))
                        .painter(Disc {
                            color: swatch::OTHER,
                        }),
                )
            },
        },
        Story {
            name: "A painter behind the child, one in front of it, and both",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        (".painter(..)", (true, false)),
                        (".foreground_painter(..)", (false, true)),
                        (".painter(..).foreground_painter(..)", (true, true)),
                    ],
                    |(behind, in_front)| {
                        let mut paint = CustomPaint::new();
                        if behind {
                            paint = paint.painter(Disc {
                                color: swatch::OTHER,
                            });
                        }
                        if in_front {
                            paint = paint.foreground_painter(Diagonals {
                                color: swatch::LINE,
                            });
                        }
                        stage::left(paint.child(child()))
                    },
                )
            },
        },
        Story {
            name: "An icon read from its SVG path data, at three sizes",
            build: || {
                stage::cases(96.0, &[("16", 16.0), ("32", 32.0), ("64", 64.0)], |side| {
                    let outline =
                        Path::try_from_svg(HEART).expect("BUG: the page's own path data is valid");
                    stage::left(
                        CustomPaint::new()
                            .size(Size::new(side, side))
                            .painter(Icon {
                                outline,
                                color: swatch::OTHER,
                            }),
                    )
                })
            },
        },
    ],
};
