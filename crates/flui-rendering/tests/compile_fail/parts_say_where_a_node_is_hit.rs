//! `hit_over_child` and `hit_under_child` say all of where the node itself is hit: a type that says it
//! by `hit` or `hit_self` too does not compile.

use flui_foundation::inspect::Inspect;
use flui_rendering::RenderObject;
use flui_rendering::layout::{Hit, Hooks, Mounted, Render, RenderConfig, Through};
use flui_rendering::protocol::BoxProtocol;

#[derive(RenderConfig, Inspect)]
struct SaysItTwice {}

impl Render for SaysItTwice {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|_| Hit::ABSORB)
        .hit_under_child(|_, _| None);
}

fn main() {
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(SaysItTwice {}));
}
