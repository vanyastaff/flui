use flui::painting::typography::TextStyle;
use flui::prelude::*;
use flui::rendering::objects::FlexDirection;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Flex);

/// Three boxes of different sizes on both axes.
fn boxes() -> (SizedBox, SizedBox, SizedBox) {
    (
        stage::tile(swatch::SUBJECT, 48.0, 24.0),
        stage::tile(swatch::OTHER, 32.0, 40.0),
        stage::tile(swatch::SUBJECT, 40.0, 32.0),
    )
}

/// The two directions a flex runs in.
const DIRECTIONS: [(&str, FlexDirection); 2] = [
    ("FlexDirection::Horizontal", FlexDirection::Horizontal),
    ("FlexDirection::Vertical", FlexDirection::Vertical),
];

pub(super) const PAGE: Page = Page {
    slug: "flex",
    title: "Flex",
    summary: "Lays its children out in a line whose direction is a value, not a type.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Each FlexDirection",
            build: || {
                stage::cases(232.0, &DIRECTIONS, |direction| {
                    stage::ground(136.0, Flex::new(direction, boxes()))
                })
            },
        },
        Story {
            name: "Every MainAxisAlignment of a horizontal flex",
            build: || {
                stage::cases(232.0, &stage::MAIN_AXIS_ALIGNMENTS, |alignment| {
                    stage::ground(
                        56.0,
                        Flex::new(FlexDirection::Horizontal, boxes())
                            .main_axis_alignment(alignment),
                    )
                })
            },
        },
        Story {
            name: "Every MainAxisAlignment of a vertical flex",
            build: || {
                stage::cases(232.0, &stage::MAIN_AXIS_ALIGNMENTS, |alignment| {
                    stage::ground(
                        160.0,
                        Flex::new(FlexDirection::Vertical, boxes()).main_axis_alignment(alignment),
                    )
                })
            },
        },
        Story {
            name: "Every CrossAxisAlignment but the baseline, in each direction",
            build: || {
                Column::new((
                    stage::cases(232.0, &stage::CROSS_AXIS_ALIGNMENTS, |alignment| {
                        stage::ground(
                            56.0,
                            Flex::new(FlexDirection::Horizontal, boxes())
                                .cross_axis_alignment(alignment),
                        )
                    }),
                    stage::cases(232.0, &stage::CROSS_AXIS_ALIGNMENTS, |alignment| {
                        stage::ground(
                            112.0,
                            Flex::new(FlexDirection::Vertical, boxes())
                                .cross_axis_alignment(alignment),
                        )
                    }),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .boxed()
            },
        },
        Story {
            name: "Every MainAxisSize, the children at the end",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        ("MainAxisSize::Min", MainAxisSize::Min),
                        ("MainAxisSize::Max", MainAxisSize::Max),
                    ],
                    |size| {
                        stage::ground(
                            56.0,
                            stage::left(
                                Flex::new(FlexDirection::Horizontal, boxes())
                                    .main_axis_alignment(MainAxisAlignment::End)
                                    .main_axis_size(size),
                            ),
                        )
                    },
                )
            },
        },
        Story {
            name: "Every VerticalDirection of a vertical flex",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        ("VerticalDirection::Down", VerticalDirection::Down),
                        ("VerticalDirection::Up", VerticalDirection::Up),
                    ],
                    |direction| {
                        stage::ground(
                            136.0,
                            Flex::new(FlexDirection::Vertical, boxes())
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
                    232.0,
                    &[
                        ("spacing(0.0)", 0.0),
                        ("spacing(8.0)", 8.0),
                        ("spacing(24.0)", 24.0),
                    ],
                    |spacing| {
                        stage::ground(
                            56.0,
                            Flex::new(FlexDirection::Horizontal, boxes()).spacing(spacing),
                        )
                    },
                )
            },
        },
        Story {
            name: "Each TextBaseline, the children on their baselines",
            build: || {
                stage::cases(
                    248.0,
                    &[
                        ("TextBaseline::Alphabetic", TextBaseline::Alphabetic),
                        ("TextBaseline::Ideographic", TextBaseline::Ideographic),
                    ],
                    |baseline| {
                        stage::ground(
                            104.0,
                            Flex::new(
                                FlexDirection::Horizontal,
                                (
                                    Text::new("Small"),
                                    Text::new("Large").style(TextStyle::new().with_font_size(32.0)),
                                ),
                            )
                            .cross_axis_alignment(CrossAxisAlignment::Baseline)
                            .text_baseline(baseline),
                        )
                    },
                )
            },
        },
    ],
};
