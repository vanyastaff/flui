use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(RotatedBox);

/// A 96 by 32 box, marked at its top-left corner, turned by quarter turns;
/// the layout turns with it.
fn turned(quarter_turns: i32) -> BoxedView {
    stage::left(
        ColoredBox::new(swatch::GROUND)
            .child(RotatedBox::new(quarter_turns).child(stage::marked(96.0, 32.0))),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "rotated-box",
    title: "RotatedBox",
    summary: "Rotates its child by quarter turns before layout.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "No turn",
            build: || turned(0),
        },
        Story {
            name: "One quarter turn: 32 wide and 96 tall",
            build: || turned(1),
        },
        Story {
            name: "Every quarter turn, negative turns included",
            build: || {
                stage::cases(
                    112.0,
                    &[
                        ("RotatedBox::new(-1)", -1),
                        ("RotatedBox::new(0)", 0),
                        ("RotatedBox::new(1)", 1),
                        ("RotatedBox::new(2)", 2),
                        ("RotatedBox::new(3)", 3),
                    ],
                    turned,
                )
            },
        },
    ],
};
