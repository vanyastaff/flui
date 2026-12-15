use flui_widgets::{Nested, Routable};

#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/org/:org")]
    Org { org: u32, route: Nested<SettingsRoute> },
    #[nest("/org/:team")]
    Team { team: String, route: Nested<SettingsRoute> },
}

#[derive(Routable, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
}

fn main() {}
