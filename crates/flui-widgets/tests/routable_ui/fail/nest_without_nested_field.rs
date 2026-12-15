use flui_widgets::Routable;

#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/settings")]
    Settings,
    #[nest("/org/:org")]
    Org { org: u32 },
}

fn main() {}
