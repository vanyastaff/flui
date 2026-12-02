use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(FractionalTranslation);

pub(super) const PAGE: Page = Page {
    slug: "fractional-translation",
    title: "FractionalTranslation",
    summary: "Paints its child moved by a fraction of the child's own size.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Half its width to the right, a quarter of its height down",
            build: || {
                stage::ground(
                    120.0,
                    Center::new().child(
                        ColoredBox::new(swatch::OTHER)
                            .child(FractionalTranslation::new(0.5, 0.25).child(stage::subject())),
                    ),
                )
            },
        },
        Story {
            name: "Offsets in fractions of its own size",
            build: || {
                stage::cases(
                    160.0,
                    &[
                        ("FractionalTranslation::new(0.0, 0.0)", (0.0, 0.0)),
                        ("FractionalTranslation::new(1.0, 0.0)", (1.0, 0.0)),
                        ("FractionalTranslation::new(0.0, 0.5)", (0.0, 0.5)),
                        ("FractionalTranslation::new(-0.5, -0.5)", (-0.5, -0.5)),
                    ],
                    |(dx, dy)| {
                        stage::ground(
                            112.0,
                            Center::new().child(
                                ColoredBox::new(swatch::OTHER).child(
                                    FractionalTranslation::new(dx, dy).child(stage::subject()),
                                ),
                            ),
                        )
                    },
                )
            },
        },
    ],
};
