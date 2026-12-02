use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

pub(super) const PAGE: Page = Page {
    slug: "align",
    title: "Align",
    summary: "Places its child at an alignment inside itself.",
    shows: shows![Align],
    stories: &[
        Story {
            name: "Top left",
            build: || {
                stage::ground(
                    120.0,
                    Align::new(Alignment::TOP_LEFT).child(stage::subject()),
                )
            },
        },
        Story {
            name: "Bottom right",
            build: || {
                stage::ground(
                    120.0,
                    Align::new(Alignment::BOTTOM_RIGHT).child(stage::subject()),
                )
            },
        },
        Story {
            name: "Height factor 2: twice its child's height",
            build: || {
                Align::new(Alignment::CENTER)
                    .height_factor(2.0)
                    .child(stage::subject())
                    .boxed()
            },
        },
    ],
};
