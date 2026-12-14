use flui_widgets::{Nested, Routable};

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/me")]
    Me(Nested<SettingsRoute>),
    #[nest("/admin")]
    Admin(Nested<SettingsRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
    #[route("/privacy")]
    Privacy,
}

fn main() {
    let me = AppRoute::Me(Nested::new(SettingsRoute::Privacy));
    let admin = AppRoute::Admin(Nested::new(SettingsRoute::Privacy));
    assert_eq!(me.to_path().as_str(), "/me/privacy");
    assert_eq!(admin.to_path().as_str(), "/admin/privacy");
    assert_eq!(AppRoute::from_path(&me.to_path()), Ok(me));
    assert_eq!(AppRoute::from_path(&admin.to_path()), Ok(admin));
}
