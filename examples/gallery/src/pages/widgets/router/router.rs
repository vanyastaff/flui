use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Nested, Outlet, Router);

/// The locations of the stories' Router: a home and a nested settings flow.
#[derive(Routable, Clone, Debug, PartialEq)]
enum DemoRoute {
    #[route("/")]
    Home,
    #[nest("/settings")]
    Settings(Nested<SettingsRoute>),
}

/// The settings flow's own locations, below `/settings`.
#[derive(Routable, Clone, Debug, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
    #[route("/privacy")]
    Privacy,
}

/// A Router opened at `location` in an area 240 by 160. A settings run is one shell: a band of
/// the other color over the `Outlet` that shows the run's pages, each a box of its own width.
fn router(location: &str) -> BoxedView {
    let router = Router::from_location(location, |route: &DemoRoute, _ctx| match route {
        DemoRoute::Home => stage::tile(swatch::GROUND, 240.0, 160.0).boxed(),
        DemoRoute::Settings(_) => Column::new((
            stage::tile(swatch::OTHER, 240.0, 24.0),
            SizedBox::new(240.0, 136.0).child(Outlet::new(
                |page: &SettingsRoute, _ctx| match page {
                    SettingsRoute::Index => stage::tile(swatch::SUBJECT, 120.0, 136.0).boxed(),
                    SettingsRoute::Privacy => stage::tile(swatch::SUBJECT, 200.0, 136.0).boxed(),
                },
            )),
        ))
        .boxed(),
    })
    .expect("BUG: the stories' locations parse");
    stage::left(SizedBox::new(240.0, 160.0).child(router))
}

pub(super) const PAGE: Page = Page {
    slug: "router",
    title: "Router",
    summary: "Keeps navigation as a stack of route values; a nested route's run shows in an Outlet.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "At the home",
            build: || router("/"),
        },
        Story {
            name: "A deep link into the nested settings flow: one shell, two pages in its Outlet",
            build: || router("/settings/privacy"),
        },
    ],
};
