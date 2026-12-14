// The derive finds the child field by the last segment of its type's
// spelling, since a macro sees no types: an application's own type named
// `Nested` is read as a child field, and in a `#[route]` variant it is
// refused as one.
use flui_widgets::Routable;

#[derive(Clone, PartialEq)]
struct Nested<T>(T);

#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/pair")]
    Pair { pair: Nested<u8> },
}

fn main() {}
