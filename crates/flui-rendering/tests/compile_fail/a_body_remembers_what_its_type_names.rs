//! A body reads and leaves a memory only where the configuration names one with `#[remembers(..)]`.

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
        cx.remember(());
        Ok(room.clamp(Size::ZERO))
    }
}

fn main() {}
