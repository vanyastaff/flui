use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

pub(super) const PAGE: Page = Page {
    slug: "unconstrained-box",
    title: "UnconstrainedBox",
    summary: "Lets its child take its own size, whatever the parent asks.",
    shows: shows![UnconstrainedBox],
    stories: &[
        Story {
            name: "A 48 by 48 box in an area that would stretch it",
            build: || stage::ground(96.0, UnconstrainedBox::new().child(stage::subject())),
        },
        Story {
            name: "At the top left",
            build: || {
                stage::ground(
                    96.0,
                    UnconstrainedBox::new()
                        .alignment(Alignment::TOP_LEFT)
                        .child(stage::subject()),
                )
            },
        },
    ],
};
