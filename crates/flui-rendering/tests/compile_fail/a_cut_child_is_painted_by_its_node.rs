//! A clip of the child alone is opened by the `paint` hook, which draws what lies outside it: a type
//! that draws nothing of its own cuts the whole node, with `clip` or `clip_in_paint`.

use flui_foundation::geometry::{Point, Rect};
use flui_foundation::inspect::Inspect;
use flui_painting::paint::Clip;
use flui_rendering::layout::{Hooks, Mounted, Render, RenderConfig, Through};
use flui_rendering::{RenderObject, protocol::BoxProtocol, traits::PaintClip};

#[derive(RenderConfig, Inspect)]
struct Unpainted {}

impl Render for Unpainted {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.clip_child(|shown| Some(PaintClip::Rect {
        rect: Rect::from_origin_size(Point::ZERO, shown.size),
        behavior: Clip::HardEdge,
    }));
}

fn main() {
    let _: Box<dyn RenderObject<BoxProtocol>> = Box::new(Mounted::new(Unpainted {}));
}
