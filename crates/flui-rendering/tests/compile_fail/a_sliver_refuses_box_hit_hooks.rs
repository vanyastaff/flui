//! A sliver is hit in its hit test extent, so a type that is hit elsewhere or in a part of it is
//! refused in a sliver tree, one error for each hook.

use flui_foundation::geometry::{Point, Rect};
use flui_foundation::inspect::Inspect;
use flui_rendering::layout::{Hooks, Mounted, Render, RenderConfig, Through};
use flui_painting::paint::Clip;
use flui_rendering::{RenderObject, protocol::SliverProtocol, traits::PaintClip};

#[derive(RenderConfig, Inspect)]
struct Shaped {}

impl Render for Shaped {
    type Children = Through;
    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE.hit_shape(|shown, at| at.dx < shown.size.width / 2.0);
}

#[derive(RenderConfig, Inspect)]
struct Reaching {}

impl Render for Reaching {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit_area(|shown, _kind| Some(Rect::from_origin_size(Point::ZERO, shown.size)));
}

#[derive(RenderConfig, Inspect)]
struct HitInPart {}

impl Render for HitInPart {
    type Children = Through;
    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE.hit_self(|shown, at| at.dx < shown.size.width / 2.0);
}

#[derive(RenderConfig, Inspect)]
struct ShownElsewhere {}

impl Render for ShownElsewhere {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.asks_child_outside_size();
}

#[derive(RenderConfig, Inspect)]
struct Cut {}

impl Render for Cut {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.clip(|shown| Some(PaintClip::Rect {
        rect: Rect::from_origin_size(Point::ZERO, shown.size),
        behavior: Clip::HardEdge,
    }));
}

fn main() {
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(Shaped {}));
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(Reaching {}));
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(HitInPart {}));
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(ShownElsewhere {}));
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(Cut {}));
}
