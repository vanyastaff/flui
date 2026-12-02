use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(LimitedBox);

pub(super) const PAGE: Page = Page {
    slug: "limited-box",
    title: "LimitedBox",
    summary: "Limits its child only where its parent sets no limit.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "In this page's unbounded height: limited to 64",
            build: || {
                LimitedBox::new(96.0, 64.0)
                    .child(SizedBox::expand().child(ColoredBox::new(swatch::SUBJECT)))
                    .boxed()
            },
        },
        Story {
            name: "In a 96 by 32 box: the limit is not used",
            build: || {
                stage::left(
                    SizedBox::new(96.0, 32.0)
                        .child(LimitedBox::new(48.0, 64.0).child(ColoredBox::new(swatch::SUBJECT))),
                )
            },
        },
    ],
};
