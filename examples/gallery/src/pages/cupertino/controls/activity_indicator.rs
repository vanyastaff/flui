use flui::cupertino::CupertinoActivityIndicator;
use flui::prelude::*;

use crate::page::{Page, Story};

pub(super) const PAGE: Page = Page {
    slug: "cupertino-activity-indicator",
    title: "CupertinoActivityIndicator",
    summary: "An iOS-style spinner for work of unknown length.",
    shows: shows![CupertinoActivityIndicator],
    stories: &[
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
    ],
};
