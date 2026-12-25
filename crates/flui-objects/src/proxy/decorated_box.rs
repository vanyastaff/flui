//! [`RenderDecoratedBox`]: paints a [`BoxDecoration`] around its child.
//!
//! The decoration paints either behind the child (`DecorationPosition::Background`,
//! the default) or in front of it (`Foreground`). The child is hit first, wherever it lies in
//! the box; where it is not, the box is hit in the shape of the decoration, whose rounded
//! corners leave out the rect's corners.

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Untyped, Value};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through};

use crate::decoration_paint::paint_decoration;
use crate::decoration_position::DecorationPosition;

/// A render object that paints a [`BoxDecoration`] before or after its
/// child, and is hit where the decoration is.
#[derive(Debug, RenderConfig)]
pub struct RenderDecoratedBox {
    #[affects(paint)]
    decoration: BoxDecoration,
    #[affects(paint)]
    position: DecorationPosition,
    /// Kept on the render object rather than on the decoration.
    #[affects(paint)]
    anti_alias: bool,
}

impl RenderDecoratedBox {
    /// Paints `decoration` behind the child.
    #[must_use]
    pub const fn new(decoration: BoxDecoration) -> Self {
        Self {
            decoration,
            position: DecorationPosition::Background,
            anti_alias: true,
        }
    }

    /// Whether the decoration is painted behind the child or in front of it.
    #[must_use]
    pub const fn with_position(mut self, position: DecorationPosition) -> Self {
        self.position = position;
        self
    }

    /// Whether the background's edges are anti-aliased, as they are by default.
    ///
    /// Reaches the background fill only: the border, shadow and image passes
    /// keep the default; what they should do when it is off is unspecified.
    #[must_use]
    pub const fn with_anti_alias(mut self, anti_alias: bool) -> Self {
        self.anti_alias = anti_alias;
        self
    }

    /// The decoration.
    #[must_use]
    pub const fn decoration(&self) -> &BoxDecoration {
        &self.decoration
    }
}

/// The rect the decoration is drawn and hit in.
fn decorated(size: Size) -> Rect {
    Rect::from_origin_size(Point::ZERO, size)
}

impl Inspect for RenderDecoratedBox {
    fn kind(&self) -> &'static str {
        "RenderDecoratedBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        #[expect(
            deprecated,
            reason = "BoxDecoration is a composite with no typed value"
        )]
        out.value("decoration", Value::Debug(Untyped::new(&self.decoration)));
        out.field("position", &self.position)
            .default(&DecorationPosition::Background);
    }
}

impl Render for RenderDecoratedBox {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|shown, ctx| {
            let node = shown.node;
            if node.position == DecorationPosition::Foreground {
                ctx.paint_child();
            }
            let options = DecorationPaintOptions::with_anti_alias(node.anti_alias);
            paint_decoration(ctx, &node.decoration, decorated(shown.size), options);
            if node.position == DecorationPosition::Background {
                ctx.paint_child();
            }
        })
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque))
        .hit_self(|shown, at| shown.node.decoration.hit_test(decorated(shown.size), at));
}
