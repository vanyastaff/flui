use flui::painting::typography::SharedText;
use flui::prelude::*;
use flui::widgets::{ListDetailStrategy, RawButton, Restore};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(AdaptiveRouterScene, NavigationBlocker, RouteLink);

#[derive(Routable, Clone, Debug, PartialEq, Eq)]
enum DemoRoute {
    #[route("/")]
    Home,
    #[route("/item/:id")]
    Detail { id: u32 },
}

fn chip(label: impl Into<SharedText>, active: bool) -> BoxedView {
    let bg = if active {
        swatch::SUBJECT
    } else {
        swatch::GROUND
    };
    ColoredBox::new(bg)
        .child(Padding::symmetric(10.0, 6.0).child(Text::new(label)))
        .boxed()
}

fn route_link_story() -> BoxedView {
    let router = Router::new(DemoRoute::Home, |route: &DemoRoute, ctx| match route {
        DemoRoute::Home => {
            let active = RouteLink::is_active(ctx, &DemoRoute::Home);
            Padding::all(12.0)
                .child(
                    Column::new((
                        Text::new("Home route"),
                        RouteLink::new(DemoRoute::Detail { id: 42 }, chip("Open item 42", active)),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Start)
                    .spacing(8.0),
                )
                .boxed()
        }
        DemoRoute::Detail { id } => {
            let handle = Router::<DemoRoute>::of(ctx).ok();
            Padding::all(12.0)
                .child(
                    Column::new((
                        Text::new(format!("Item {id}")),
                        RawButton::new(chip("Back", false)).on_pressed(move |_ctx| {
                            if let Some(router) = &handle {
                                let _ = router.pop();
                            }
                        }),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Start)
                    .spacing(8.0),
                )
                .boxed()
        }
    });
    stage::ground(176.0, router)
}

fn blocker_story() -> BoxedView {
    let router = Router::new(DemoRoute::Home, |route: &DemoRoute, _ctx| match route {
        DemoRoute::Home => NavigationBlocker::<DemoRoute>::new(
            Padding::all(12.0).child(
                Column::new((
                    Text::new("Unsaved form (navigation blocked)"),
                    RouteLink::new(DemoRoute::Detail { id: 1 }, chip("Attempt leave", false)),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(8.0),
            ),
        )
        .when(true)
        .boxed(),
        DemoRoute::Detail { id } => Padding::all(12.0)
            .child(Text::new(format!("Item {id}")))
            .boxed(),
    });
    stage::ground(176.0, router)
}

fn adaptive_scene_story() -> BoxedView {
    let router = Router::new(DemoRoute::Home, |_route: &DemoRoute, _ctx| {
        let strategy =
            ListDetailStrategy::new(240.0, |primary: &DemoRoute, secondary: &DemoRoute| {
                matches!(
                    (primary, secondary),
                    (DemoRoute::Home, DemoRoute::Detail { .. })
                )
            });
        AdaptiveRouterScene::new(strategy, |pane: &DemoRoute, _ctx| match pane {
            DemoRoute::Home => ColoredBox::new(swatch::GROUND)
                .child(Padding::all(12.0).child(Text::new("Primary list pane")))
                .boxed(),
            DemoRoute::Detail { id } => ColoredBox::new(swatch::OTHER)
                .child(Padding::all(12.0).child(Text::new(format!("Detail pane #{id}"))))
                .boxed(),
        })
        .boxed()
    })
    .restore(Restore::new(vec![
        DemoRoute::Home,
        DemoRoute::Detail { id: 7 },
    ]));
    stage::ground(176.0, router)
}

pub(super) const PAGE: Page = Page {
    slug: "router-controls",
    title: "Router controls",
    summary: "Typed links, multi-instance navigation blockers, and adaptive two-pane scenes.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Typed navigation with RouteLink",
            build: route_link_story,
        },
        Story {
            name: "Guarded navigation with NavigationBlocker",
            build: blocker_story,
        },
        Story {
            name: "Two-pane layout with AdaptiveRouterScene",
            build: adaptive_scene_story,
        },
    ],
};
