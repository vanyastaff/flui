//! `RenderConstraintsTransformBox`: one child without the bounds of its parent along an axis or
//! both.

use flui_foundation::geometry::{Axis, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Hooks, Kept, KidsOf, LayoutContext, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

use super::shifted_box::aligned_offset;
use crate::proxy::clip::behavior_change;
use crate::shown::clip_to_box;

/// A render object that lets its child take the size it would have with no bounds, along both
/// axes or along all but the [`constrained_axis`](Self::constrained_axis).
///
/// The box takes the child's size as far as its own bounds allow and aligns the child in it, so
/// the child may leave the box. What leaves it is cut by the
/// [`clip_behavior`](Self::clip_behavior): in the picture, in the hits and for assistive
/// technology.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderConstraintsTransformBox {
    #[affects(layout)]
    alignment: Alignment,
    #[affects(layout)]
    constrained_axis: Option<Axis>,
    #[affects(by = behavior_change)]
    clip_behavior: Clip,
}

impl RenderConstraintsTransformBox {
    /// A box that keeps its bounds for the child along `constrained_axis` alone.
    #[must_use]
    pub const fn new(
        alignment: Alignment,
        constrained_axis: Option<Axis>,
        clip_behavior: Clip,
    ) -> Self {
        Self {
            alignment,
            constrained_axis,
            clip_behavior,
        }
    }

    /// Where the child lies in the box.
    #[must_use]
    pub const fn alignment(&self) -> Alignment {
        self.alignment
    }

    /// The axis along which the child keeps the bounds of the box, if any.
    #[must_use]
    pub const fn constrained_axis(&self) -> Option<Axis> {
        self.constrained_axis
    }

    /// How a child that leaves the box is cut; [`Clip::None`] cuts nothing.
    #[must_use]
    pub const fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }
}

impl Inspect for RenderConstraintsTransformBox {
    fn kind(&self) -> &'static str {
        "RenderConstraintsTransformBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("alignment", &self.alignment).unit(Unit::Fraction);
        out.field("constrained_axis", &self.constrained_axis);
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl Render for RenderConstraintsTransformBox {
    type Children = One<BoxProtocol, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip(|shown| clip_to_box(shown.size, shown.node.clip_behavior, shown.overflows()));
}

impl BoxLayout for RenderConstraintsTransformBox {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let Some(child) = child else {
            return Ok(room.clamp(Size::ZERO));
        };
        let inside = [Axis::Horizontal, Axis::Vertical]
            .into_iter()
            .filter(|axis| self.constrained_axis != Some(*axis))
            .fold(room, Room::open);
        let child = child.layout(inside)?;
        let own = child.size();
        let size = room.clamp(own);
        child.place(aligned_offset(self.alignment, size, own));
        Ok(size)
    }
}
