use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(FractionallySizedBox);

pub(super) const PAGE: Page = Page {
    slug: "fractionally-sized-box",
    title: "FractionallySizedBox",
    summary: "Sizes its child to a fraction of the space it is given.",
    shows: SHOWS,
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
        Story {
            name: "Width factors 0.25, 0.5, 0.75 and 1",
            build: || {
                stage::cases(
                    360.0,
                    &[
                        ("width_factor(0.25)", 0.25),
                        ("width_factor(0.5)", 0.5),
                        ("width_factor(0.75)", 0.75),
                        ("width_factor(1.0)", 1.0),
                    ],
                    |factor| {
                        stage::ground(
                            48.0,
                            FractionallySizedBox::new()
                                .width_factor(factor)
                                .child(ColoredBox::new(swatch::SUBJECT)),
                        )
                    },
                )
            },
        },
        Story {
            name: "A quarter of each axis at every alignment",
            build: || {
                stage::cases(200.0, &stage::ALIGNMENTS, |alignment| {
                    stage::ground(
                        96.0,
                        FractionallySizedBox::new()
                            .width_factor(0.25)
                            .height_factor(0.25)
                            .alignment(alignment)
                            .child(ColoredBox::new(swatch::SUBJECT)),
                    )
                })
            },
        },
    ],
};
