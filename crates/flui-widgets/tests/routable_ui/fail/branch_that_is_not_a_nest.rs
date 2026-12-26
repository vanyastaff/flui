use flui_widgets::{Nested, Routable};

#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[nest("/", branches)]
    Tabs(Nested<TabRoute>),
}

#[derive(Routable, Clone, PartialEq)]
enum TabRoute {
    #[nest("/feed")]
    Feed(Nested<FeedRoute>),
    #[route("/about")]
    About,
}

#[derive(Routable, Clone, PartialEq)]
enum FeedRoute {
    #[route("/")]
    Index,
}

fn main() {}
