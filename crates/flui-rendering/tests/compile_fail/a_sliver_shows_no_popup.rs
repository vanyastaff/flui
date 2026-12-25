//! A popup's surface shows a box, so a type that is a popup boundary is refused in a sliver tree.

use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{Boundary, Hooks, Mounted, Render, RenderConfig, Through};
use flui_rendering::{RenderObject, protocol::SliverProtocol};

#[derive(RenderConfig, Inspect)]
struct Popup {
    id: PopupId,
}

impl Render for Popup {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.popup(|popup| popup.id);
}

fn main() {
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(Popup {}));
}
