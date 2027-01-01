//! Where the child lies is read by the hooks of a type that says it is kept.

use flui_foundation::geometry::Size;
use flui_foundation::inspect::Inspect;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Hooks, KidsOf, LayoutContext, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

#[derive(RenderConfig, Inspect)]
struct Forgets {}

impl Render for Forgets {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE.hit_self(|shown, _| shown.child_rect().is_some());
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

fn main() {}
