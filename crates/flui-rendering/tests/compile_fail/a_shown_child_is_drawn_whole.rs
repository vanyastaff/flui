//! A `present` hook shows the child through a matrix: a type that would hide that child from a hit,
//! or cut it in the coordinates the matrix moves, does not compile.

use flui_foundation::inspect::Inspect;
use flui_rendering::RenderObject;
use flui_rendering::layout::{Hooks, Mounted, Render, RenderConfig, Through};
use flui_rendering::protocol::BoxProtocol;

#[derive(RenderConfig, Inspect)]
struct Draws {}

impl Render for Draws {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .present(|_| None)
        .only_drawn(|_, _| true);
}

#[derive(RenderConfig, Inspect)]
struct Cuts {}

impl Render for Cuts {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .present(|_| None)
        .clip_in_paint(|_| None);
}

fn main() {
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(Draws {}));
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(Cuts {}));
}
