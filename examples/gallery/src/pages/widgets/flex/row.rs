use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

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
    shows: shows![Row],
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
    ],
};
