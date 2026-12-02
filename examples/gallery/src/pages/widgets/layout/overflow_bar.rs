use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(OverflowBar);

/// Three boxes 72 wide and of different heights: a row of them is 216 wide before its spacing.
fn boxes() -> (SizedBox, SizedBox, SizedBox) {
    (
        stage::tile(swatch::SUBJECT, 72.0, 24.0),
        stage::tile(swatch::OTHER, 72.0, 32.0),
        stage::tile(swatch::SUBJECT, 72.0, 16.0),
    )
}

/// `bar` in an area `width` wide.
fn within(width: f64, bar: OverflowBar<(SizedBox, SizedBox, SizedBox)>) -> BoxedView {
    stage::left(
        SizedBox::width(width).child(
            ColoredBox::new(swatch::GROUND).child(Align::new(Alignment::TOP_LEFT).child(bar)),
        ),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "overflow-bar",
    title: "OverflowBar",
    summary: "Lays its children out in a row while they fit the width, and in a column when they do not.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A row in an area 280 wide, a column in one 160 wide",
            build: || {
                stage::cases(
                    296.0,
                    &[("280 wide", 280.0), ("160 wide", 160.0)],
                    |width| within(width, OverflowBar::new(boxes())),
                )
            },
        },
        Story {
            name: "Spacing 0, 8 and 24 in the row, which no longer fits at 24",
            build: || {
                stage::cases(
                    296.0,
                    &[
                        ("spacing(0.0)", 0.0),
                        ("spacing(8.0)", 8.0),
                        ("spacing(24.0)", 24.0),
                    ],
                    |spacing| within(240.0, OverflowBar::new(boxes()).spacing(spacing)),
                )
            },
        },
        Story {
            name: "Every MainAxisAlignment of the row",
            build: || {
                stage::cases(296.0, &stage::MAIN_AXIS_ALIGNMENTS, |alignment| {
                    within(280.0, OverflowBar::new(boxes()).alignment(alignment))
                })
            },
        },
        Story {
            name: "Overflow spacing 0, 8 and 24 in the column",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("overflow_spacing(0.0)", 0.0),
                        ("overflow_spacing(8.0)", 8.0),
                        ("overflow_spacing(24.0)", 24.0),
                    ],
                    |spacing| within(160.0, OverflowBar::new(boxes()).overflow_spacing(spacing)),
                )
            },
        },
        Story {
            name: "Every OverflowBarAlignment of the column",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("OverflowBarAlignment::Start", OverflowBarAlignment::Start),
                        ("OverflowBarAlignment::End", OverflowBarAlignment::End),
                        ("OverflowBarAlignment::Center", OverflowBarAlignment::Center),
                    ],
                    |alignment| {
                        within(
                            160.0,
                            OverflowBar::new(boxes()).overflow_alignment(alignment),
                        )
                    },
                )
            },
        },
        Story {
            name: "Each overflow direction of the column",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("VerticalDirection::Down", VerticalDirection::Down),
                        ("VerticalDirection::Up", VerticalDirection::Up),
                    ],
                    |direction| {
                        within(
                            160.0,
                            OverflowBar::new(boxes()).overflow_direction(direction),
                        )
                    },
                )
            },
        },
    ],
};
