//! `RenderAnimatedAlign`: one child at a place of the room around it that an animation moves.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::Alignment;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, KidsOf, LayoutContext, One, Render, RenderConfig, Room, Tracked,
};
use flui_rendering::protocol::BoxProtocol;

use super::align::{align, usable_factor};

/// A [`RenderAlign`](super::RenderAlign) whose alignment is the value of an animation.
///
/// A tick lays this box out again and rebuilds nothing. An alignment that is not finite leaves the
/// last one, and the centre stands before the first.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedAlign {
    #[affects(layout)]
    alignment: Tracked<Alignment>,
    #[affects(layout)]
    width_factor: Option<f64>,
    #[affects(layout)]
    height_factor: Option<f64>,
}

impl RenderAnimatedAlign {
    /// A box with no factors.
    #[must_use]
    pub fn new(alignment: Rc<dyn Animation<Alignment>>) -> Self {
        Self {
            alignment: Tracked::new(alignment),
            width_factor: None,
            height_factor: None,
        }
    }

    /// Makes the box `factor` times as wide as its child.
    ///
    /// A factor below 0 or not finite leaves the box as it is without one.
    #[must_use]
    pub fn with_width_factor(mut self, factor: f64) -> Self {
        self.width_factor = usable_factor(factor);
        self
    }

    /// Makes the box `factor` times as high as its child.
    ///
    /// A factor below 0 or not finite leaves the box as it is without one.
    #[must_use]
    pub fn with_height_factor(mut self, factor: f64) -> Self {
        self.height_factor = usable_factor(factor);
        self
    }

    /// Where the child is placed: the last usable value of the animation.
    #[must_use]
    pub const fn alignment(&self) -> Alignment {
        *self.alignment.value()
    }
}

impl Inspect for RenderAnimatedAlign {
    fn kind(&self) -> &'static str {
        "RenderAnimatedAlign"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("alignment", &self.alignment())
            .unit(Unit::Fraction);
        out.field("width_factor", &self.width_factor);
        out.field("height_factor", &self.height_factor);
    }
}

impl Render for RenderAnimatedAlign {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderAnimatedAlign {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        align(
            room,
            child,
            self.alignment(),
            self.width_factor,
            self.height_factor,
        )
    }
}
