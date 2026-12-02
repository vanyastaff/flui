use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Positioned);

pub(super) const PAGE: Page = Page {
    slug: "positioned",
    title: "Positioned",
    summary: "Places a child of a stack at distances from the stack's edges.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "16 from the right and the bottom",
            build: || {
                stage::left(Stack::new((
                    stage::tile(swatch::GROUND, 160.0, 112.0),
                    Positioned::new(stage::subject()).right(16.0).bottom(16.0),
                )))
            },
        },
        Story {
            name: "Stretched between left 16 and right 16, 24 tall",
            build: || {
                stage::left(Stack::new((
                    stage::tile(swatch::GROUND, 160.0, 112.0),
                    Positioned::new(ColoredBox::new(swatch::SUBJECT))
                        .left(16.0)
                        .right(16.0)
                        .top(16.0)
                        .height(24.0),
                )))
            },
        },
        Story {
            name: "Fill: every edge at 0",
            build: || {
                stage::left(Stack::new((
                    stage::tile(swatch::GROUND, 160.0, 112.0),
                    Positioned::fill(Padding::all(8.0).child(ColoredBox::new(swatch::OTHER))),
                )))
            },
        },
    ],
};
