use flui_view::navigation::RoutePath;
use flui_widgets::{Nested, Routable};

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/settings")]
    Settings(Nested<SettingsRoute>),
    #[nest("/org/:org")]
    Org { org: u32, route: Nested<OrgRoute> },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
    #[route("/privacy")]
    Privacy,
}

// A type of `#[nest]` variants alone, one of them at the root.
#[derive(Routable, Debug, Clone, PartialEq)]
enum OrgRoute {
    #[nest("/")]
    Root(Nested<SettingsRoute>),
}

fn main() {
    let privacy = AppRoute::from(SettingsRoute::Privacy);
    assert_eq!(privacy.to_path().as_str(), "/settings/privacy");
    assert_eq!(AppRoute::from_path(&privacy.to_path()), Ok(privacy));

    let org = |settings: SettingsRoute| AppRoute::Org {
        org: 3,
        route: Nested::new(OrgRoute::from(settings)),
    };
    assert_eq!(org(SettingsRoute::Index).to_path().as_str(), "/org/3");
    assert_eq!(
        AppRoute::from_path(&RoutePath::parse("/org/3").expect("a location")),
        Ok(org(SettingsRoute::Index))
    );
    let inner = org(SettingsRoute::Privacy);
    assert_eq!(inner.to_path().as_str(), "/org/3/privacy");
    assert_eq!(AppRoute::from_path(&inner.to_path()), Ok(inner));

    // `Nested` derefs to its child and gives it up.
    let nested = Nested::new(SettingsRoute::Privacy);
    assert_eq!(*nested, SettingsRoute::Privacy);
    assert_eq!(nested.into_inner(), SettingsRoute::Privacy);
}
