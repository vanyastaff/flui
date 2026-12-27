use flui_widgets::{Nested, Routable};

#[derive(Routable, Debug, Clone, PartialEq)]
enum Child {
    #[route("/")]
    Home,
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum BadRedirect {
    #[route("/old/:rest")]
    #[redirect("/files/:..rest")]
    ParamVsCatchAll { rest: Vec<String> },
    #[route("/docs/:..path")]
    #[redirect("/legacy/:path")]
    CatchAllVsParam { path: Vec<String> },
    #[nest("/sub")]
    #[redirect("/old-sub")]
    OnNest(Nested<Child>),
}

fn main() {}

