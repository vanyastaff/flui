//! [`RenderAnimatedDecoratedBox`]: a [`RenderDecoratedBox`](crate::RenderDecoratedBox) whose
//! decoration follows an animation.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::inspect::{Fields, Inspect, Untyped, Value};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through, Tracked};

use crate::decoration_paint::{decorated, paint_around_child};
use crate::decoration_position::DecorationPosition;

/// Paints the [`BoxDecoration`] an animation holds before or after its child, and is hit where
/// that decoration is. A tick repaints and lays nothing out.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedDecoratedBox {
    #[affects(paint)]
    decoration: Tracked<BoxDecoration>,
    #[affects(paint)]
    position: DecorationPosition,
}

impl RenderAnimatedDecoratedBox {
    /// Paints what `decoration` holds behind the child.
    #[must_use]
    pub fn new(decoration: Rc<dyn Animation<BoxDecoration>>) -> Self {
        Self {
            decoration: Tracked::new(decoration),
            position: DecorationPosition::Background,
        }
    }

    /// Whether the decoration is painted behind the child or in front of it.
    #[must_use]
    pub const fn with_position(mut self, position: DecorationPosition) -> Self {
        self.position = position;
        self
    }

    /// The last decoration read off the animation.
    #[must_use]
    pub const fn decoration(&self) -> &BoxDecoration {
        self.decoration.value()
    }
}

impl Inspect for RenderAnimatedDecoratedBox {
    fn kind(&self) -> &'static str {
        "RenderAnimatedDecoratedBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        #[expect(
            deprecated,
            reason = "BoxDecoration is a composite with no typed value"
        )]
        out.value(
            "decoration",
            Value::Debug(Untyped::new(self.decoration.value())),
        );
        out.field("position", &self.position)
            .default(&DecorationPosition::Background);
    }
}

impl Render for RenderAnimatedDecoratedBox {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|shown, ctx| {
            let node = shown.node;
            let options = DecorationPaintOptions::default();
            paint_around_child(ctx, node.decoration(), None, node.position, options);
        })
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque))
        .hit_self(|shown, at| shown.node.decoration().hit_test(decorated(shown.size), at));
}
