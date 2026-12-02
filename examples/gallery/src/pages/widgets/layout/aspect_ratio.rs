use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(AspectRatio);

/// A box 160 wide whose height the aspect ratio decides.
fn of_ratio(ratio: f64) -> BoxedView {
    stage::left(
        SizedBox::width(160.0)
            .child(AspectRatio::new(ratio).child(ColoredBox::new(swatch::SUBJECT))),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "aspect-ratio",
    title: "AspectRatio",
    summary: "Sizes its child to a width-to-height ratio.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "16 to 9, 160 wide",
            build: || of_ratio(16.0 / 9.0),
        },
        Story {
            name: "Square, 160 wide",
            build: || of_ratio(1.0),
        },
        Story {
            name: "Ratios from tall to wide",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("AspectRatio::new(9.0 / 16.0)", 9.0 / 16.0),
                        ("AspectRatio::new(3.0 / 4.0)", 3.0 / 4.0),
                        ("AspectRatio::new(1.0)", 1.0),
                        ("AspectRatio::new(4.0 / 3.0)", 4.0 / 3.0),
                        ("AspectRatio::new(2.0)", 2.0),
                    ],
                    |ratio| {
                        stage::left(SizedBox::new(96.0, 176.0).child(stage::left(
                            AspectRatio::new(ratio).child(ColoredBox::new(swatch::SUBJECT)),
                        )))
                    },
                )
            },
        },
    ],
};
