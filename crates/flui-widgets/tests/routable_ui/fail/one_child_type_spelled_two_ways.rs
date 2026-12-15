// The derive compares child types by name: `SettingsRoute` and
// `crate::SettingsRoute` are one, and neither variant gets `From`. An alias
// is a name it cannot see through, so each variant gets `From` of one type,
// and rustc reports the second at its field.
use flui_widgets::{Nested, Routable};

type Preferences = SettingsRoute;

#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/me")]
    Me(Nested<SettingsRoute>),
    #[nest("/admin")]
    Admin(Nested<Preferences>),
}

#[derive(Routable, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
}

fn main() {}
