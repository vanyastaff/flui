use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

pub(super) const PAGE: Page = Page {
    slug: "fractionally-sized-box",
    title: "FractionallySizedBox",
    summary: "Sizes its child to a fraction of the space it is given.",
    shows: shows![FractionallySizedBox],
    stories: &[
        Story {
            name: "Half the width, the full height",
            build: || {
                stage::ground(
                    80.0,
                    FractionallySizedBox::new()
                        .width_factor(0.5)
                        .child(ColoredBox::new(swatch::SUBJECT)),
                )
            },
        },
        Story {
            name: "A quarter of the width and half the height, at the bottom right",
            build: || {
                stage::ground(
                    80.0,
                    FractionallySizedBox::new()
                        .width_factor(0.25)
                        .height_factor(0.5)
                        .alignment(Alignment::BOTTOM_RIGHT)
                        .child(ColoredBox::new(swatch::SUBJECT)),
                )
            },
        },
    ],
};
