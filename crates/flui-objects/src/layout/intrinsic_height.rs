//! `RenderIntrinsicHeight`: a box as high as its child has a use for.

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::Inspect;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, End, KidsOf, LayoutContext, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

/// A render object that makes its child as high as its content has a use for in the width of the
/// room, and no higher.
///
/// The children of a row in it are all as high as the highest of them. Where the room leaves no
/// choice of the height the child is not asked.
#[derive(Debug, Clone, Default, RenderConfig, Inspect)]
pub struct RenderIntrinsicHeight {}

impl RenderIntrinsicHeight {
    /// The box; there is nothing to configure.
    #[must_use]
    pub const fn new() -> Self {
        Self {}
    }
}

impl Render for RenderIntrinsicHeight {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderIntrinsicHeight {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let Some(child) = child else {
            return Ok(room.clamp(Size::ZERO));
        };
        let mut given = room;
        if !room.is_tight_along(Axis::Vertical) {
            let content = child.ask(room.asking(Axis::Vertical, End::Most))?;
            let height = room.clamp(Size::new(0.0, content.height)).height;
            given = given.give(Axis::Vertical, height..=height);
        }
        let child = child.layout(given)?;
        let size = given.clamp(child.size());
        child.place(Offset::ZERO);
        Ok(size)
    }
}
