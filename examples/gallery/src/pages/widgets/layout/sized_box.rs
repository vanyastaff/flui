use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

/// `sized` painted in the subject color, at the left of the page.
fn painted(sized: SizedBox) -> BoxedView {
    Align::new(Alignment::CENTER_LEFT)
        .child(sized.child(ColoredBox::new(swatch::SUBJECT)))
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "sized-box",
    title: "SizedBox",
    summary: "Gives its child a fixed width, height or both.",
    shows: shows![SizedBox],
    stories: &[
        Story {
            name: "120 by 48",
            build: || painted(SizedBox::new(120.0, 48.0)),
        },
        Story {
            name: "Square, 64",
            build: || painted(SizedBox::square(64.0)),
        },
        Story {
            name: "Expand: fills the area it is given",
            build: || {
                stage::ground(
                    96.0,
                    SizedBox::expand().child(ColoredBox::new(swatch::SUBJECT)),
                )
            },
        },
    ],
};
