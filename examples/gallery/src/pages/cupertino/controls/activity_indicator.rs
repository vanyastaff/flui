use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{motion, stage, swatch};

shows!(CupertinoActivityIndicator);

pub(super) const PAGE: Page = Page {
    slug: "cupertino-activity-indicator",
    title: "CupertinoActivityIndicator",
    summary: "An iOS-style spinner for work of unknown length.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Spinning, once its button starts it",
            build: || {
                motion::on_demand(|animating| {
                    stage::left(CupertinoActivityIndicator::new().animating(animating))
                })
            },
        },
        Story {
            name: "Stopped",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoActivityIndicator::new().animating(false))
                    .boxed()
            },
        },
        Story {
            name: "Partially revealed, as a pull to refresh draws it",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoActivityIndicator::partially_revealed(0.5))
                    .boxed()
            },
        },
        Story {
            name: "Radius 20",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(
                        CupertinoActivityIndicator::new()
                            .animating(false)
                            .radius(20.0),
                    )
                    .boxed()
            },
        },
        Story {
            name: "Revealed by a quarter at a time",
            build: || {
                stage::cases(
                    136.0,
                    &[
                        ("partially_revealed(0.0)", 0.0),
                        ("partially_revealed(0.25)", 0.25),
                        ("partially_revealed(0.5)", 0.5),
                        ("partially_revealed(0.75)", 0.75),
                        ("partially_revealed(1.0)", 1.0),
                    ],
                    |progress| {
                        stage::left(CupertinoActivityIndicator::partially_revealed(progress))
                    },
                )
            },
        },
        Story {
            name: "Radii 8, 10, 16 and 24",
            build: || {
                stage::cases(
                    136.0,
                    &[
                        ("radius(8.0)", 8.0),
                        ("radius(10.0)", 10.0),
                        ("radius(16.0)", 16.0),
                        ("radius(24.0)", 24.0),
                    ],
                    |radius| {
                        stage::left(
                            CupertinoActivityIndicator::new()
                                .animating(false)
                                .radius(radius),
                        )
                    },
                )
            },
        },
        Story {
            name: "In the subject and other colors",
            build: || {
                stage::cases(
                    136.0,
                    &[
                        ("color(swatch::SUBJECT)", swatch::SUBJECT),
                        ("color(swatch::OTHER)", swatch::OTHER),
                    ],
                    |color| {
                        stage::left(
                            CupertinoActivityIndicator::new()
                                .animating(false)
                                .radius(16.0)
                                .color(color),
                        )
                    },
                )
            },
        },
    ],
};
