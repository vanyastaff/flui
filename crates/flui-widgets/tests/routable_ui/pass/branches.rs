use flui_widgets::{Nested, Routable};

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/login")]
    Login,
    #[nest("/", branches)]
    Tabs(Nested<TabRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum TabRoute {
    #[nest("/feed")]
    Feed(Nested<PageRoute>),
    #[nest("/user/:user")]
    User { user: u32, route: Nested<PageRoute> },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PageRoute {
    #[route("/")]
    Index,
}

fn main() {
    let user = AppRoute::from(TabRoute::User {
        user: 7,
        route: Nested::new(PageRoute::Index),
    });
    assert_eq!(user.to_path().as_str(), "/user/7");
    assert_eq!(AppRoute::from_path(&user.to_path()), Ok(user));
    assert_eq!(AppRoute::parse("/login"), Ok(AppRoute::Login));
}
