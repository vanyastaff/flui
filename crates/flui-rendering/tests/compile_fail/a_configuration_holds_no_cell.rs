// A write through a cell would change a render configuration with nothing marked.
use std::cell::Cell;
use std::rc::Rc;

use flui_rendering::layout::RenderConfig;

#[derive(RenderConfig)]
struct Tint {
    #[affects(paint)]
    strength: Rc<Cell<f64>>,
}

fn main() {}
