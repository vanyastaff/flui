//! `RenderLimitedBox`: an end for a room that has none.

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Hooks, KidsOf, LayoutContext, Limit, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

/// A render object that gives its child an end where the room has none.
///
/// Along an axis that has an end the cap is ignored. In a scrolling list a child would otherwise
/// have nothing to lay itself out against: a text in it never wraps, a picture has no size.
///
/// # Example
///
/// ```
/// use flui_objects::RenderLimitedBox;
///
/// // Cap width at 240, leave height alone.
/// let node = RenderLimitedBox::new(Some(240.0), None);
/// assert_eq!(node.max_width(), Some(240.0));
/// assert_eq!(node.max_height(), None);
/// ```
#[derive(Debug, Clone, Default, RenderConfig)]
pub struct RenderLimitedBox {
    #[affects(layout)]
    max_width: Option<f64>,
    #[affects(layout)]
    max_height: Option<f64>,
}

impl RenderLimitedBox {
    /// The caps for an open width and an open height; `None` caps nothing.
    #[must_use]
    pub const fn new(max_width: Option<f64>, max_height: Option<f64>) -> Self {
        Self {
            max_width,
            max_height,
        }
    }

    /// A cap for the width alone.
    #[must_use]
    pub const fn width(max_width: f64) -> Self {
        Self::new(Some(max_width), None)
    }

    /// A cap for the height alone.
    #[must_use]
    pub const fn height(max_height: f64) -> Self {
        Self::new(None, Some(max_height))
    }

    /// A cap for each.
    #[must_use]
    pub const fn both(max_width: f64, max_height: f64) -> Self {
        Self::new(Some(max_width), Some(max_height))
    }

    /// The width given where the room has none.
    #[must_use]
    pub const fn max_width(&self) -> Option<f64> {
        self.max_width
    }

    /// The height given where the room has none.
    #[must_use]
    pub const fn max_height(&self) -> Option<f64> {
        self.max_height
    }

    fn capped(&self, room: Room) -> Room {
        [
            (Axis::Horizontal, self.max_width),
            (Axis::Vertical, self.max_height),
        ]
        .into_iter()
        .fold(room, |room, (axis, cap)| match (room.limit(axis), cap) {
            (Limit::Open, Some(cap)) => room.give(axis, room.least(axis)..=cap),
            _ => room,
        })
    }
}

impl Inspect for RenderLimitedBox {
    fn kind(&self) -> &'static str {
        "RenderLimitedBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("max_width", &self.max_width)
            .unit(Unit::LogicalPx);
        out.field("max_height", &self.max_height)
            .unit(Unit::LogicalPx);
    }
}

impl Render for RenderLimitedBox {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE.same_room(|caps, shown, next| caps.capped(shown) == caps.capped(next));
}

impl BoxLayout for RenderLimitedBox {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let Some(child) = child else {
            return Ok(room.clamp(Size::ZERO));
        };
        let child = child.layout(self.capped(room))?;
        let size = child.size();
        child.place(Offset::ZERO);
        Ok(size)
    }
}
