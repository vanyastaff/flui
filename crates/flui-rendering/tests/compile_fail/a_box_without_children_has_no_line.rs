//! No walk reads the line of a box that has no child, so one that says a line does not compile.

use flui_foundation::geometry::Size;
use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{
    BoxLayout, Hooks, LayoutContext, Line, Mounted, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::{RenderObject, RenderResult};

#[derive(RenderConfig, Inspect)]
struct Ruled {}

impl Render for Ruled {
    type Children = ();
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.line(|_, _| Line::At(8.0));
}

impl BoxLayout for Ruled {
    fn layout(&self, room: Room, (): (), _: &mut LayoutContext<'_, Self>) -> RenderResult<Size> {
        Ok(room.fill(Size::ZERO))
    }
}

fn main() {
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(Ruled {}));
}
