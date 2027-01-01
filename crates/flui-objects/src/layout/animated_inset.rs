//! `RenderAnimatedInset`: one child inside the edges of its box by insets that an animation moves.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::geometry::{EdgeInsets, Offset, RelativeRect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::paint::Clip;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Hooks, Kept, KidsOf, LayoutContext, One, Render, RenderConfig, Room, Tracked,
};
use flui_rendering::protocol::BoxProtocol;

use crate::proxy::clip::behavior_change;
use crate::shown::clip_to_box;

/// A box whose child lies in the rectangle an animation describes by its distances from the edges.
///
/// In a room of one size, as `Positioned::fill` gives in a stack, the child takes that rectangle
/// whole: what a stack does with a child positioned at all four edges. An inset may be negative,
/// which lets the child leave the box, and where two opposite ones overlap the child has no extent.
///
/// The box cuts such a child itself, by its [`Clip`]: a stack around it sees a box that fills it and
/// cuts nothing. A tick lays this box out again and rebuilds nothing. A rectangle with an inset, or
/// a sum of two opposite ones, that is not finite leaves the last one, and no insets stand before
/// the first.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedInset {
    #[affects(layout)]
    rect: Tracked<RelativeRect>,
    #[affects(by = behavior_change)]
    clip_behavior: Clip,
}

impl RenderAnimatedInset {
    /// A box that cuts its child by `clip_behavior` where it leaves the box.
    #[must_use]
    pub fn new(rect: Rc<dyn Animation<RelativeRect>>, clip_behavior: Clip) -> Self {
        Self {
            rect: Tracked::new(rect),
            clip_behavior,
        }
    }

    /// Where the child lies: the last usable value of the animation.
    #[must_use]
    pub const fn rect(&self) -> RelativeRect {
        *self.rect.value()
    }

    /// How a child that leaves the box is cut.
    #[must_use]
    pub const fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }
}

impl Inspect for RenderAnimatedInset {
    fn kind(&self) -> &'static str {
        "RenderAnimatedInset"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("rect", &self.rect()).unit(Unit::LogicalPx);
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl Render for RenderAnimatedInset {
    type Children = One<BoxProtocol, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip(|shown| clip_to_box(shown.size, shown.node.clip_behavior, shown.overflows()));
}

impl BoxLayout for RenderAnimatedInset {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let rect = self.rect();
        let insets = EdgeInsets {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        let inside = match child {
            Some(child) => {
                let child = child.layout(room.deflate(insets))?;
                let size = child.size();
                child.place(Offset::new(rect.left, rect.top));
                size
            }
            None => Size::ZERO,
        };
        // Up to `f64::MAX`: a box publishes no infinite size.
        Ok(room.clamp(Size::new(
            (inside.width + insets.horizontal_total()).clamp(0.0, f64::MAX),
            (inside.height + insets.vertical_total()).clamp(0.0, f64::MAX),
        )))
    }
}
