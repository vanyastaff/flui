use flui_view::navigation::RoutePath;
use flui_widgets::Routable;

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/articles/:id")]
    #[redirect("/posts/:id")]
    #[redirect("/legacy/article/:id")]
    Article { id: u32 },
    #[route("/docs/:..path")]
    Docs { path: Vec<String> },
    #[route("/:..segments")]
    NotFound { segments: Vec<String> },
}

fn main() {
    // Redirects parse to the canonical variant and print the canonical path.
    let from_posts = AppRoute::from_path(&RoutePath::parse("/posts/42").unwrap()).unwrap();
    assert_eq!(from_posts, AppRoute::Article { id: 42 });
    assert_eq!(from_posts.to_path().as_str(), "/articles/42");

    let from_legacy =
        AppRoute::from_path(&RoutePath::parse("/legacy/article/7").unwrap()).unwrap();
    assert_eq!(from_legacy, AppRoute::Article { id: 7 });

    // Catch-all with prefix beats global catch-all and matches 0+ trailing segments.
    let docs_root = AppRoute::from_path(&RoutePath::parse("/docs").unwrap()).unwrap();
    assert_eq!(docs_root, AppRoute::Docs { path: vec![] });
    assert_eq!(docs_root.to_path().as_str(), "/docs");

    let docs_deep = AppRoute::from_path(&RoutePath::parse("/docs/guide/routing").unwrap()).unwrap();
    assert_eq!(
        docs_deep,
        AppRoute::Docs {
            path: vec!["guide".into(), "routing".into()]
        }
    );
    assert_eq!(docs_deep.to_path().as_str(), "/docs/guide/routing");

    // Global catch-all matches anything else without shadowing `/`.
    let home = AppRoute::from_path(&RoutePath::parse("/").unwrap()).unwrap();
    assert_eq!(home, AppRoute::Home);

    let unknown = AppRoute::from_path(&RoutePath::parse("/foo/bar").unwrap()).unwrap();
    assert_eq!(
        unknown,
        AppRoute::NotFound {
            segments: vec!["foo".into(), "bar".into()]
        }
    );
    assert_eq!(unknown.to_path().as_str(), "/foo/bar");
}

