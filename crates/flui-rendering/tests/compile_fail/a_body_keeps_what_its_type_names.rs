//! A body leaves a value for the hooks only where the configuration names its type with `#[keeps(..)]`.

use flui_foundation::geometry::Size;
use flui_foundation::inspect::Inspect;
use flui_rendering::RenderResult;
use flui_rendering::layout::{BoxLayout, KidsOf, LayoutContext, One, Render, RenderConfig, Room};
use flui_rendering::protocol::BoxProtocol;

#[derive(RenderConfig, Inspect)]
struct RenderForgetful {}

impl Render for RenderForgetful {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderForgetful {
    fn layout(
        &self,
        room: Room,
        _: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        cx.keep(1.0);
        Ok(room.clamp(Size::ZERO))
    }
}

fn main() {}
