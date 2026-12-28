use flui_widgets::{Nested, Routable};

#[derive(Routable, Debug, Clone, PartialEq)]
enum Child {
    #[route("/")]
    Home,
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum BadCatchAll {
    #[route("/files/:..rest/tail")]
    NonFinal { rest: Vec<String> },
    #[route("/bad/:..slug")]
    NonVec { slug: String },
    #[nest("/sub/:..rest")]
    InNest { rest: Vec<String>, child: Nested<Child> },
    #[route("/dup", root, root)]
    DupRoot,
}

fn main() {}

