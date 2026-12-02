use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(SizedBox);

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
    shows: SHOWS,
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
        Story {
            name: "Every constructor on a box at least 16 by 16, in a 160 by 64 area",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        (
                            "SizedBox::new(96.0, 32.0)",
                            SizedBox::new as fn(f64, f64) -> SizedBox,
                        ),
                        ("SizedBox::square(48.0)", |_, _| SizedBox::square(48.0)),
                        ("SizedBox::width(96.0)", |width, _| SizedBox::width(width)),
                        ("SizedBox::height(32.0)", |_, height| {
                            SizedBox::height(height)
                        }),
                        ("SizedBox::expand()", |_, _| SizedBox::expand()),
                        ("SizedBox::shrink()", |_, _| SizedBox::shrink()),
                    ],
                    |constructor| {
                        stage::left(
                            SizedBox::new(160.0, 64.0).child(
                                ColoredBox::new(swatch::GROUND).child(stage::left(
                                    constructor(96.0, 32.0).child(
                                        ConstrainedBox::new(BoxConstraints::new(
                                            16.0,
                                            f64::INFINITY,
                                            16.0,
                                            f64::INFINITY,
                                        ))
                                        .child(ColoredBox::new(swatch::SUBJECT)),
                                    ),
                                )),
                            ),
                        )
                    },
                )
            },
        },
    ],
};
