use flui_widgets::{Nested, Routable};

#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/settings")]
    Settings(Nested<SettingsRoute>, Nested<SettingsRoute>),
    #[nest("/org")]
    Org {
        first: Nested<SettingsRoute>,
        second: Nested<SettingsRoute>,
    },
}

#[derive(Routable, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
}

fn main() {}
