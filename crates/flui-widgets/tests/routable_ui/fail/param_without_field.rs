use flui_widgets::{Nested, Routable};

#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/note/:id")]
    Note,
    #[nest("/org/:org")]
    Org { route: Nested<SettingsRoute> },
    #[nest("/team/:team")]
    Team(Nested<SettingsRoute>),
}

#[derive(Routable, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
}

fn main() {}
