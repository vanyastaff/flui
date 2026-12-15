use flui_widgets::{Nested, Routable};

#[derive(Clone, PartialEq)]
struct Settings;

#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/settings")]
    Settings(Nested<Settings>),
}

fn main() {}
