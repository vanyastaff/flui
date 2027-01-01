//! Laying a child out takes it, and so does placing it: neither is done twice, and a child that is
//! laid out is not asked any more.

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::Inspect;
use flui_rendering::RenderResult;
use flui_rendering::layout::{BoxLayout, KidsOf, LayoutContext, One, Render, RenderConfig, Room};
use flui_rendering::protocol::BoxProtocol;

#[derive(RenderConfig, Inspect)]
struct RenderTwice {}

impl Render for RenderTwice {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderTwice {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let child = child.expect("a child");
        let first = child.layout(room)?;
        let second = child.layout(room)?;
        child.ask(room)?;
        first.place(Offset::ZERO);
        first.place(Offset::ZERO);
        Ok(second.size())
    }
}

fn main() {}
