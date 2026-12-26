//! A popup's surface shows a box, so a type with a `popup` hook is refused in a sliver tree.

use flui_foundation::{IdMint, PopupId};
use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{Hooks, Mounted, Render, RenderConfig, Through};
use flui_rendering::{RenderObject, protocol::SliverProtocol};

#[derive(RenderConfig, Inspect)]
struct Popup {
    #[affects(paint)]
    #[inspect(debug)]
    id: PopupId,
}

impl Render for Popup {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.popup(|popup| popup.id);
}

fn main() {
    let id: PopupId = IdMint::new().next().expect("an id");
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(Popup { id }));
}
