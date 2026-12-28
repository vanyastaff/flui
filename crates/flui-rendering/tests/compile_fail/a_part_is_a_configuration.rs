// A part of a configuration is a configuration, and one that may be absent stands in an `Option`.
use flui_rendering::layout::RenderConfig;

#[derive(RenderConfig)]
struct Dot {
    #[affects(paint)]
    radius: f64,
}

#[derive(RenderConfig)]
struct OfANumber {
    #[affects(part)]
    width: f64,
}

#[derive(RenderConfig)]
struct AlwaysThere {
    #[affects(part = paint)]
    dot: Dot,
}

fn main() {}
