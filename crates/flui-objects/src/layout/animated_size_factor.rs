//! `RenderAnimatedSizeFactor`: a box as large along one axis as its child times the value of an
//! animation.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::geometry::{Axis, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::Alignment;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, KidsOf, LayoutContext, One, Render, RenderConfig, Room, Sampled, Tracked,
};
use flui_rendering::protocol::BoxProtocol;

use super::align::{align, usable_factor};

/// A box that unrolls its child along `axis`: its extent there is that of the child times the
/// value of an animation, 1 being the whole of it. A factor below 0 is 0.
///
/// The child is laid out in full and may leave the box, which cuts nothing itself. Across `axis`
/// the box takes the room, or the child's extent times a fixed factor. A tick lays this box out
/// again and rebuilds nothing; a value that is not finite leaves the last one, and 1 stands before
/// the first.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedSizeFactor {
    #[affects(layout)]
    axis: Axis,
    #[affects(layout)]
    factor: Tracked<f64>,
    #[affects(layout)]
    alignment: Alignment,
    #[affects(layout)]
    cross_factor: Option<f64>,
}

impl RenderAnimatedSizeFactor {
    /// A box with its child at `alignment`, that takes the room across `axis`. An alignment that is
    /// not finite is the centre.
    #[must_use]
    pub fn new(axis: Axis, factor: Rc<dyn Animation<f64>>, alignment: Alignment) -> Self {
        Self {
            axis,
            factor: Tracked::new(factor).with_fallback(1.0),
            alignment: if alignment.is_usable() {
                alignment
            } else {
                Alignment::CENTER
            },
            cross_factor: None,
        }
    }

    /// Makes the box `factor` times as large across its axis as its child.
    ///
    /// A factor below 0 or not finite leaves the box as it is without one.
    #[must_use]
    pub fn with_cross_factor(mut self, factor: f64) -> Self {
        self.cross_factor = usable_factor(factor);
        self
    }

    /// The part of the child's extent along the axis the box takes.
    #[must_use]
    pub const fn factor(&self) -> f64 {
        self.factor.value().max(0.0)
    }
}

impl Inspect for RenderAnimatedSizeFactor {
    fn kind(&self) -> &'static str {
        "RenderAnimatedSizeFactor"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("axis", &self.axis);
        out.field("factor", &self.factor()).unit(Unit::Fraction);
        out.field("alignment", &self.alignment).unit(Unit::Fraction);
        out.field("cross_factor", &self.cross_factor);
    }
}

impl Render for RenderAnimatedSizeFactor {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderAnimatedSizeFactor {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let along = Some(self.factor());
        let (width_factor, height_factor) = match self.axis {
            Axis::Horizontal => (along, self.cross_factor),
            Axis::Vertical => (self.cross_factor, along),
        };
        align(room, child, self.alignment, width_factor, height_factor)
    }
}
