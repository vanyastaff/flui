use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Padding);

/// A padded box on the ground color, which shows through as the padding.
fn padded(padding: Padding) -> BoxedView {
    Align::new(Alignment::CENTER_LEFT)
        .child(ColoredBox::new(swatch::GROUND).child(padding.child(stage::subject())))
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "padding",
    title: "Padding",
    summary: "Insets its child by the given edges.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "All edges, 16",
            build: || padded(Padding::all(16.0)),
        },
        Story {
            name: "Symmetric: 32 horizontal, 8 vertical",
            build: || padded(Padding::symmetric(32.0, 8.0)),
        },
        Story {
            name: "Only: 48 left, 24 bottom",
            build: || padded(Padding::only(48.0, 0.0, 0.0, 24.0)),
        },
    ],
};
