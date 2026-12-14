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

// The child type spelled two ways: one name, so neither variant gets `From`.
#[derive(Routable, Debug, Clone, PartialEq)]
enum SpelledRoute {
    #[nest("/me")]
    Me(Nested<SettingsRoute>),
    #[nest("/admin")]
    Admin(Nested<crate::SettingsRoute>),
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

    let spelled = SpelledRoute::Admin(Nested::new(SettingsRoute::Index));
    assert_eq!(spelled.to_path().as_str(), "/admin");
    assert_eq!(SpelledRoute::from_path(&spelled.to_path()), Ok(spelled));
}
