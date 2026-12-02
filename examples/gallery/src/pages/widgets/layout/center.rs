use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

pub(super) const PAGE: Page = Page {
    slug: "center",
    title: "Center",
    summary: "Centers its child inside itself.",
    shows: shows![Center],
    stories: &[
        Story {
            name: "In the area it is given",
            build: || stage::ground(120.0, Center::new().child(stage::subject())),
        },
        Story {
            name: "Height factor 1.5: one and a half times its child's height",
            build: || {
                Center::new()
                    .height_factor(1.5)
                    .child(stage::subject())
                    .boxed()
            },
        },
    ],
};
