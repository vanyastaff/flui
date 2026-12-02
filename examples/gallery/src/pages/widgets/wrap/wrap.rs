use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Wrap);

/// Seven boxes, more than one run of `narrow` holds.
fn boxes() -> Vec<BoxedView> {
    (0..7)
        .map(|index| {
            let color = if index % 2 == 0 {
                swatch::SUBJECT
            } else {
                swatch::OTHER
            };
            stage::tile(color, 96.0, 32.0).boxed()
        })
        .collect::<Vec<BoxedView>>()
}

/// `wrap` in an area 320 wide, where a run holds three of the boxes.
fn narrow(wrap: Wrap) -> BoxedView {
    stage::left(SizedBox::width(320.0).child(wrap))
}

pub(super) const PAGE: Page = Page {
    slug: "wrap",
    title: "Wrap",
    summary: "Lays its children out in runs, starting a new run when one is full.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Runs from the start",
            build: || narrow(Wrap::new(boxes())),
        },
        Story {
            name: "8 between children and between runs, runs centered",
            build: || {
                narrow(
                    Wrap::new(boxes())
                        .spacing(8.0)
                        .run_spacing(8.0)
                        .alignment(WrapAlignment::Center),
                )
            },
        },
        Story {
            name: "Every WrapAlignment of the children in a run",
            build: || {
                stage::cases(232.0, &WRAP_ALIGNMENTS, |alignment| {
                    stage::ground(96.0, Wrap::new(runs()).spacing(4.0).alignment(alignment))
                })
            },
        },
        Story {
            name: "Every WrapAlignment of the runs",
            build: || {
                stage::cases(232.0, &WRAP_ALIGNMENTS, |alignment| {
                    stage::ground(
                        120.0,
                        Wrap::new(runs()).spacing(4.0).run_alignment(alignment),
                    )
                })
            },
        },
        Story {
            name: "Every WrapCrossAlignment",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        ("WrapCrossAlignment::Start", WrapCrossAlignment::Start),
                        ("WrapCrossAlignment::End", WrapCrossAlignment::End),
                        ("WrapCrossAlignment::Center", WrapCrossAlignment::Center),
                    ],
                    |alignment| {
                        stage::ground(
                            96.0,
                            Wrap::new(runs())
                                .spacing(4.0)
                                .cross_axis_alignment(alignment),
                        )
                    },
                )
            },
        },
        Story {
            name: "Each direction, runs down and up",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        (
                            "Axis::Horizontal, VerticalDirection::Down",
                            (Axis::Horizontal, VerticalDirection::Down),
                        ),
                        (
                            "Axis::Horizontal, VerticalDirection::Up",
                            (Axis::Horizontal, VerticalDirection::Up),
                        ),
                        (
                            "Axis::Vertical, VerticalDirection::Down",
                            (Axis::Vertical, VerticalDirection::Down),
                        ),
                        (
                            "Axis::Vertical, VerticalDirection::Up",
                            (Axis::Vertical, VerticalDirection::Up),
                        ),
                    ],
                    |(direction, vertical)| {
                        stage::ground(
                            120.0,
                            Wrap::new(runs())
                                .spacing(4.0)
                                .run_spacing(4.0)
                                .direction(direction)
                                .vertical_direction(vertical),
                        )
                    },
                )
            },
        },
        Story {
            name: "Spacing and run spacing 0, 4 and 12",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        ("spacing(0.0).run_spacing(0.0)", 0.0),
                        ("spacing(4.0).run_spacing(4.0)", 4.0),
                        ("spacing(12.0).run_spacing(12.0)", 12.0),
                    ],
                    |spacing| {
                        stage::ground(
                            120.0,
                            Wrap::new(runs()).spacing(spacing).run_spacing(spacing),
                        )
                    },
                )
            },
        },
    ],
};

/// Every way a wrap places its children in a run, or its runs in itself.
const WRAP_ALIGNMENTS: [(&str, WrapAlignment); 6] = [
    ("WrapAlignment::Start", WrapAlignment::Start),
    ("WrapAlignment::End", WrapAlignment::End),
    ("WrapAlignment::Center", WrapAlignment::Center),
    ("WrapAlignment::SpaceBetween", WrapAlignment::SpaceBetween),
    ("WrapAlignment::SpaceAround", WrapAlignment::SpaceAround),
    ("WrapAlignment::SpaceEvenly", WrapAlignment::SpaceEvenly),
];

/// Five boxes 48 wide and 16 to 32 tall: two runs in a cell of the cases.
fn runs() -> Vec<BoxedView> {
    [16.0, 32.0, 24.0, 16.0, 32.0]
        .into_iter()
        .enumerate()
        .map(|(index, height)| {
            let color = if index % 2 == 0 {
                swatch::SUBJECT
            } else {
                swatch::OTHER
            };
            stage::tile(color, 48.0, height).boxed()
        })
        .collect::<Vec<BoxedView>>()
}
