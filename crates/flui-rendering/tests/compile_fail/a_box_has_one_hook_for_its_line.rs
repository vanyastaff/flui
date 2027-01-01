//! A box says where its line is by one of two hooks: from its configuration, or from what its layout left.

use flui_foundation::geometry::Size;
use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{
    BoxLayout, Hooks, KidsOf, LayoutContext, Line, Mounted, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::{RenderObject, RenderResult};

#[derive(RenderConfig, Inspect)]
#[keeps(f64)]
struct Ruled {}

impl Render for Ruled {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .line(|_, _| Line::At(8.0))
        .kept_line(|line, _| Some(*line));
}

impl BoxLayout for Ruled {
    fn layout(
        &self,
        room: Room,
        _: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        Ok(room.fill(Size::ZERO))
    }
}

fn main() {
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(Ruled {}));
}
