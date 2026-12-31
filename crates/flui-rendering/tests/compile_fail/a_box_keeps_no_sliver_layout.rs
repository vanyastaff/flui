//! `Through<Kept>` keeps the constraints and the geometry of a sliver, so it serves no box tree, and
//! plain `Through` keeps neither.

use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{Hooks, Kept, Mounted, Render, RenderConfig, Through};
use flui_rendering::{RenderObject, protocol::BoxProtocol};

#[derive(RenderConfig, Inspect)]
struct Keeping {}

impl Render for Keeping {
    type Children = Through<Kept>;
}

#[derive(RenderConfig, Inspect)]
struct Forgetting {}

impl Render for Forgetting {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.visits(|shown, _| shown.laid().is_some());
}

fn main() {
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(Keeping {}));
}
