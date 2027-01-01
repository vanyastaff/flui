//! The routes of an application of articles, with every form of pattern a route takes.

use flui_widgets::prelude::*;

#[derive(Routable, Debug, Clone, PartialEq)]
pub enum AppRoute {
    #[route("/")]
    Home,
    #[route("/articles/:id")]
    #[redirect("/posts/:id")]
    #[redirect("/legacy/article/:id")]
    Article { id: u32 },
    #[route("/search")]
    Search {
        #[query]
        q: String,
    },
    #[route("/docs/:..path")]
    Docs { path: Vec<String> },
    #[route("/help")]
    Help,
    #[route("/:..segments")]
    NotFound { segments: Vec<String> },
}
