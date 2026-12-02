use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Row);

/// Three boxes of different heights, which show the cross-axis alignment.
fn boxes() -> (SizedBox, SizedBox, SizedBox) {
    (
        stage::tile(swatch::SUBJECT, 48.0, 32.0),
        stage::tile(swatch::OTHER, 48.0, 64.0),
        stage::tile(swatch::SUBJECT, 48.0, 48.0),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "row",
    title: "Row",
    summary: "Lays its children out in a horizontal line.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Start",
            build: || stage::ground(80.0, Row::new(boxes())),
        },
        Story {
            name: "Space between",
            build: || {
                stage::ground(
                    80.0,
                    Row::new(boxes()).main_axis_alignment(MainAxisAlignment::SpaceBetween),
                )
            },
        },
        Story {
            name: "Centered on both axes, 8 apart",
            build: || {
                stage::ground(
                    80.0,
                    Row::new(boxes())
                        .main_axis_alignment(MainAxisAlignment::Center)
                        .cross_axis_alignment(CrossAxisAlignment::Center)
                        .spacing(8.0),
                )
            },
        },
        Story {
            name: "Every MainAxisAlignment",
            build: || {
                stage::cases(360.0, &stage::MAIN_AXIS_ALIGNMENTS, |alignment| {
                    stage::ground(72.0, Row::new(boxes()).main_axis_alignment(alignment))
                })
            },
        },
        Story {
            name: "Every CrossAxisAlignment but the baseline",
            build: || {
                stage::cases(360.0, &stage::CROSS_AXIS_ALIGNMENTS, |alignment| {
                    stage::ground(72.0, Row::new(boxes()).cross_axis_alignment(alignment))
                })
            },
        },
        Story {
            name: "Every MainAxisSize, the children at the end",
            build: || {
                stage::cases(
                    360.0,
                    &[
                        ("MainAxisSize::Min", MainAxisSize::Min),
                        ("MainAxisSize::Max", MainAxisSize::Max),
                    ],
                    |size| {
                        stage::ground(
                            72.0,
                            stage::left(
                                Row::new(boxes())
                                    .main_axis_alignment(MainAxisAlignment::End)
                                    .main_axis_size(size),
                            ),
                        )
                    },
                )
            },
        },
        Story {
            name: "Every VerticalDirection, the children at the cross start",
            build: || {
                stage::cases(
                    360.0,
                    &[
                        ("VerticalDirection::Down", VerticalDirection::Down),
                        ("VerticalDirection::Up", VerticalDirection::Up),
                    ],
                    |direction| {
                        stage::ground(
                            72.0,
                            Row::new(boxes())
                                .cross_axis_alignment(CrossAxisAlignment::Start)
                                .vertical_direction(direction),
                        )
                    },
                )
            },
        },
        Story {
            name: "Spacing 0, 8 and 24",
            build: || {
                stage::cases(
                    360.0,
                    &[
                        ("spacing(0.0)", 0.0),
                        ("spacing(8.0)", 8.0),
                        ("spacing(24.0)", 24.0),
                    ],
                    |spacing| stage::ground(72.0, Row::new(boxes()).spacing(spacing)),
                )
            },
        },
    ],
};
