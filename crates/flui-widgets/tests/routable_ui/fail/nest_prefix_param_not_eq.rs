//! A parameter of a `#[nest]` prefix is `Eq`: a NaN would leave the run it is
//! in.

use flui_widgets::{Nested, Routable};

#[derive(Routable, Clone, PartialEq)]
enum MapRoute {
    #[nest("/zoom/:zoom")]
    At {
        zoom: f64,
        place: Nested<PlaceRoute>,
    },
}

#[derive(Routable, Clone, PartialEq)]
enum PlaceRoute {
    #[route("/")]
    Index,
}

fn main() {}
