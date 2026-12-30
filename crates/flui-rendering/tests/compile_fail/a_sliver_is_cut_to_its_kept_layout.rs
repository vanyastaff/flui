//! A sliver is cut to a shape that follows from its last layout, so a type with a clip hook keeps
//! that layout, `Through<Kept>`. A clip of the child alone is of a box.

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::inspect::Inspect;
use flui_painting::paint::Clip;
use flui_rendering::layout::{Hooks, Kept, Mounted, Render, RenderConfig, Through};
use flui_rendering::{RenderObject, protocol::SliverProtocol, traits::PaintClip};

fn whole(size: Size) -> PaintClip {
    PaintClip::Rect {
        rect: Rect::from_origin_size(Point::ZERO, size),
        behavior: Clip::HardEdge,
    }
}

#[derive(RenderConfig, Inspect)]
struct Cut {}

impl Render for Cut {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.clip(|shown| Some(whole(shown.size)));
}

#[derive(RenderConfig, Inspect)]
struct CutInPaint {}

impl Render for CutInPaint {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.clip_in_paint(|shown| Some(whole(shown.size)));
}

#[derive(RenderConfig, Inspect)]
struct CutChild {}

impl Render for CutChild {
    type Children = Through<Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|_, ctx| ctx.paint_child())
        .clip_child(|shown| Some(whole(shown.size)));
}

fn main() {
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(Cut {}));
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(CutInPaint {}));
    let _: Box<dyn RenderObject<SliverProtocol>> = Box::new(Mounted::new(CutChild {}));
}
