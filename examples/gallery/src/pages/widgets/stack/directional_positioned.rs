use flui::foundation::TextDirection;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(DirectionalPositioned);

/// A stack 160 by 112 under `direction`, with `child` placed in it.
fn placed(direction: TextDirection, child: DirectionalPositioned) -> BoxedView {
    stage::left(Directionality::new(
        direction,
        Stack::new((stage::tile(swatch::GROUND, 160.0, 112.0), child)),
    ))
}

/// The two directions text, and so a start edge, runs in.
const DIRECTIONS: [(&str, TextDirection); 2] = [
    ("TextDirection::Ltr", TextDirection::Ltr),
    ("TextDirection::Rtl", TextDirection::Rtl),
];

pub(super) const PAGE: Page = Page {
    slug: "directional-positioned",
    title: "DirectionalPositioned",
    summary: "Places a child of a stack at distances from its start and end edges, which follow the text direction.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "16 from the start and the top, in each direction",
            build: || {
                stage::cases(176.0, &DIRECTIONS, |direction| {
                    placed(
                        direction,
                        Positioned::directional(stage::subject())
                            .start(16.0)
                            .top(16.0),
                    )
                })
            },
        },
        Story {
            name: "16 from the end and the bottom, in each direction",
            build: || {
                stage::cases(176.0, &DIRECTIONS, |direction| {
                    placed(
                        direction,
                        Positioned::directional(stage::subject())
                            .end(16.0)
                            .bottom(16.0),
                    )
                })
            },
        },
        Story {
            name: "Start 16 and end 48 stretch the child between them, in each direction",
            build: || {
                stage::cases(176.0, &DIRECTIONS, |direction| {
                    placed(
                        direction,
                        Positioned::directional(ColoredBox::new(swatch::SUBJECT))
                            .start(16.0)
                            .end(48.0)
                            .top(16.0)
                            .bottom(16.0),
                    )
                })
            },
        },
        Story {
            name: "A width of 96 and a height of 24 at start 16, in each direction",
            build: || {
                stage::cases(176.0, &DIRECTIONS, |direction| {
                    placed(
                        direction,
                        Positioned::directional(ColoredBox::new(swatch::OTHER))
                            .start(16.0)
                            .top(16.0)
                            .width(96.0)
                            .height(24.0),
                    )
                })
            },
        },
    ],
};
