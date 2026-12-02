use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

/// A 96 by 32 box turned by quarter turns; the layout turns with it.
fn turned(quarter_turns: i32) -> BoxedView {
    stage::left(
        ColoredBox::new(swatch::GROUND).child(RotatedBox::new(quarter_turns).child(stage::tile(
            swatch::SUBJECT,
            96.0,
            32.0,
        ))),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "rotated-box",
    title: "RotatedBox",
    summary: "Rotates its child by quarter turns before layout.",
    shows: shows![RotatedBox],
    stories: &[
        Story {
            name: "No turn",
            build: || turned(0),
        },
        Story {
            name: "One quarter turn: 32 wide and 96 tall",
            build: || turned(1),
        },
    ],
};
