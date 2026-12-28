// A `Watched` the derive does not see, or cannot list, would never be listened to.
use flui_foundation::ChangeNotifier;
use flui_rendering::layout::{RenderConfig, Watched};

type Hidden = Watched<ChangeNotifier>;

#[derive(RenderConfig)]
struct BehindAnAlias {
    #[affects(paint)]
    source: Hidden,
}

#[derive(RenderConfig)]
struct InATuple {
    #[affects(paint)]
    source: (Watched<ChangeNotifier>, bool),
}

fn main() {}
