use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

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
    shows: shows![AspectRatio],
    stories: &[
        Story {
            name: "16 to 9, 160 wide",
            build: || of_ratio(16.0 / 9.0),
        },
        Story {
            name: "Square, 160 wide",
            build: || of_ratio(1.0),
        },
    ],
};
