use flui_widgets::{Nested, ResultType, Routable};

struct Colour;

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/colour", returns = crate::Colour)]
    PickColour,
    #[nest("/settings")]
    Settings(Nested<SettingsRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/", returns = Option<Vec<u8>>)]
    Index,
}

fn main() {
    assert_eq!(AppRoute::Home.result_type(), ResultType::of::<()>());
    assert_eq!(AppRoute::PickColour.result_type(), ResultType::of::<Colour>());
    assert_eq!(
        AppRoute::from(SettingsRoute::Index).result_type(),
        ResultType::of::<Option<Vec<u8>>>()
    );
}
