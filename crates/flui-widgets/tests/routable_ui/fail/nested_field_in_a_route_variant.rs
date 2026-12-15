use flui_widgets::{Nested, Routable};

#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/settings")]
    Settings { route: Nested<SettingsRoute> },
}

#[derive(Routable, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
}

fn main() {}
