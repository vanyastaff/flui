//! A `transform` hook shows the whole box through a matrix: a type with a hook that is read where
//! the box lies does not compile, and neither does one in a sliver tree.

use flui_foundation::inspect::Inspect;
use flui_rendering::RenderObject;
use flui_rendering::layout::{Hooks, Mounted, Render, RenderConfig, Through};
use flui_rendering::protocol::{BoxProtocol, SliverProtocol};

#[derive(RenderConfig, Inspect)]
struct Presents {}

impl Render for Presents {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .transform(|_| None)
        .present(|_| None);
}

#[derive(RenderConfig, Inspect)]
struct Turns {}

impl Render for Turns {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.transform(|_| None);
}

fn main() {
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(Presents {}));
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(Turns {}));
}
