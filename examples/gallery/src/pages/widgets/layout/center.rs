use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Center);

pub(super) const PAGE: Page = Page {
    slug: "center",
    title: "Center",
    summary: "Centers its child inside itself.",
    shows: SHOWS,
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
        Story {
            name: "Width and height factors: 1, 1.5 and 2",
            build: || {
                stage::cases(
                    160.0,
                    &[
                        ("width_factor(1.0).height_factor(1.0)", 1.0),
                        ("width_factor(1.5).height_factor(1.5)", 1.5),
                        ("width_factor(2.0).height_factor(2.0)", 2.0),
                    ],
                    |factor| {
                        stage::left(
                            ColoredBox::new(swatch::GROUND).child(
                                Center::new()
                                    .width_factor(factor)
                                    .height_factor(factor)
                                    .child(stage::subject()),
                            ),
                        )
                    },
                )
            },
        },
    ],
};
