//! [`RenderAnimatedDecoratedBox`]: a [`RenderDecoratedBox`](crate::RenderDecoratedBox) whose
//! decoration follows an animation.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::inspect::{DebugField, Fields, Inspect, Value};
use flui_interaction::pointer::HitTestBehavior;
use flui_layer::DecorationTrack;
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through, Tracked};

use crate::decoration_paint::{decorated, paint_around_child};
use crate::decoration_position::DecorationPosition;

/// Paints the [`BoxDecoration`] an animation holds before or after its child, and is hit where
/// that decoration is. A tick repaints and lays nothing out.
///
/// The whole motion can be stated at once with [`with_track`](Self::with_track) (ADR-0439 §2): the
/// raster side then draws it with no frame from this tree. Once the track has settled the node paints
/// the animation's decoration alone again.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedDecoratedBox {
    #[affects(paint)]
    decoration: Tracked<BoxDecoration, DecorationTrack>,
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

    /// The whole motion, drawn in place of the animation's decoration until it settles: a widget that
    /// states a track holds its animation at the decoration the track rests at.
    #[must_use]
    pub fn with_track(mut self, track: Option<DecorationTrack>) -> Self {
        self.decoration = self.decoration.with_track(track);
        self
    }

    /// Whether the decoration is painted behind the child or in front of it.
    #[must_use]
    pub const fn with_position(mut self, position: DecorationPosition) -> Self {
        self.position = position;
        self
    }

    /// The last decoration read off the animation, where a drawn track rests.
    #[must_use]
    pub const fn decoration(&self) -> &BoxDecoration {
        self.decoration.value()
    }

    /// The track the node's layer carries: `None` without one, and once the raster side drew it
    /// settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&DecorationTrack> {
        self.decoration.track()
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
            Value::Debug(DebugField::new(self.decoration.value())),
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
            let Some(track) = node.drawn_track() else {
                paint_around_child(ctx, node.decoration(), None, node.position, options);
                return;
            };
            if node.position == DecorationPosition::Foreground {
                ctx.paint_child();
            }
            ctx.draw_moving_decoration(track.clone(), decorated(shown.size));
            if node.position == DecorationPosition::Background {
                ctx.paint_child();
            }
        })
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque))
        .hit_self(|shown, at| shown.node.decoration().hit_test(decorated(shown.size), at));
}
