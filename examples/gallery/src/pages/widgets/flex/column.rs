use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Column);

/// Three boxes of different widths, which show the cross-axis alignment.
fn boxes() -> (SizedBox, SizedBox, SizedBox) {
    (
        stage::tile(swatch::SUBJECT, 64.0, 24.0),
        stage::tile(swatch::OTHER, 128.0, 24.0),
        stage::tile(swatch::SUBJECT, 96.0, 24.0),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "column",
    title: "Column",
    summary: "Lays its children out in a vertical line.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Start",
            build: || stage::ground(120.0, Column::new(boxes())),
        },
        Story {
            name: "Space evenly, aligned to the end",
            build: || {
                stage::ground(
                    120.0,
                    Column::new(boxes())
                        .main_axis_alignment(MainAxisAlignment::SpaceEvenly)
                        .cross_axis_alignment(CrossAxisAlignment::End),
                )
            },
        },
        Story {
            name: "Every MainAxisAlignment",
            build: || {
                stage::cases(200.0, &stage::MAIN_AXIS_ALIGNMENTS, |alignment| {
                    stage::ground(140.0, Column::new(boxes()).main_axis_alignment(alignment))
                })
            },
        },
        Story {
            name: "Every CrossAxisAlignment but the baseline",
            build: || {
                stage::cases(200.0, &stage::CROSS_AXIS_ALIGNMENTS, |alignment| {
                    stage::ground(140.0, Column::new(boxes()).cross_axis_alignment(alignment))
                })
            },
        },
        Story {
            name: "Every VerticalDirection",
            build: || {
                stage::cases(
                    200.0,
                    &[
                        ("VerticalDirection::Down", VerticalDirection::Down),
                        ("VerticalDirection::Up", VerticalDirection::Up),
                    ],
                    |direction| {
                        stage::ground(140.0, Column::new(boxes()).vertical_direction(direction))
                    },
                )
            },
        },
        Story {
            name: "Spacing 0, 8 and 24",
            build: || {
                stage::cases(
                    200.0,
                    &[
                        ("spacing(0.0)", 0.0),
                        ("spacing(8.0)", 8.0),
                        ("spacing(24.0)", 24.0),
                    ],
                    |spacing| stage::ground(140.0, Column::new(boxes()).spacing(spacing)),
                )
            },
        },
    ],
};
