// Each field of a render configuration says what the frame does again when it changes.
use flui_rendering::layout::RenderConfig;

#[derive(RenderConfig)]
struct Tint {
    #[affects(paint)]
    strength: f64,
    width: f64,
}

fn main() {}
