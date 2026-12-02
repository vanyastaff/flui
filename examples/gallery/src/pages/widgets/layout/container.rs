use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Container);

pub(super) const PAGE: Page = Page {
    slug: "container",
    title: "Container",
    summary: "Padding, color, size, margin and alignment around one child.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A color and padding of 16",
            build: || {
                stage::left(
                    Container::new()
                        .color(swatch::GROUND)
                        .padding(EdgeInsets::all(16.0))
                        .child(stage::subject()),
                )
            },
        },
        Story {
            name: "160 by 96, its child at the bottom right",
            build: || {
                stage::left(
                    Container::new()
                        .color(swatch::GROUND)
                        .width(160.0)
                        .height(96.0)
                        .alignment(Alignment::BOTTOM_RIGHT)
                        .child(stage::subject()),
                )
            },
        },
        Story {
            name: "A margin of 24 inside the ground",
            build: || {
                stage::left(
                    ColoredBox::new(swatch::GROUND).child(
                        Container::new()
                            .color(swatch::OTHER)
                            .margin(EdgeInsets::all(24.0))
                            .child(stage::subject()),
                    ),
                )
            },
        },
        Story {
            name: "Its child at every alignment",
            build: || {
                stage::cases(200.0, &stage::ALIGNMENTS, |alignment| {
                    stage::left(
                        Container::new()
                            .color(swatch::GROUND)
                            .width(144.0)
                            .height(96.0)
                            .alignment(alignment)
                            .child(stage::subject()),
                    )
                })
            },
        },
        Story {
            name: "Padding 0, 8 and 24 on every edge",
            build: || {
                stage::cases(
                    160.0,
                    &[
                        ("EdgeInsets::all(0.0)", 0.0),
                        ("EdgeInsets::all(8.0)", 8.0),
                        ("EdgeInsets::all(24.0)", 24.0),
                    ],
                    |inset| {
                        stage::left(
                            Container::new()
                                .color(swatch::GROUND)
                                .padding(EdgeInsets::all(inset))
                                .child(stage::subject()),
                        )
                    },
                )
            },
        },
    ],
};
