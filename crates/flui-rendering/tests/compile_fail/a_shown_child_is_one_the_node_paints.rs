//! A `present` hook shows the child where the matrix says, over where the layout placed it: a type
//! that paints the child itself, or keeps no place of it, does not compile.

use flui_foundation::geometry::Size;
use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{
    BoxLayout, Hooks, KidsOf, LayoutContext, Mounted, One, Render, RenderConfig, Room, Through,
};
use flui_rendering::protocol::{BoxProtocol, SliverProtocol};
use flui_rendering::{RenderObject, RenderResult};

#[derive(RenderConfig, Inspect)]
struct Paints {}

impl Render for Paints {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|_, ctx| ctx.paint_child())
        .present(|_| None);
}

#[derive(RenderConfig, Inspect)]
struct Forgets {}

impl Render for Forgets {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.present(|_| None);
}

impl BoxLayout for Forgets {
    fn layout(
        &self,
        room: Room,
        _: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        Ok(room.clamp(Size::ZERO))
    }
}

#[derive(RenderConfig, Inspect)]
struct Scrolls {}

impl Render for Scrolls {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.present(|_| None);
}

fn main() {
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(Paints {}));
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(Forgets {}));
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(Scrolls {}));
}
