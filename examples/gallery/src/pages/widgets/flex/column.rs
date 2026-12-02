use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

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
    shows: shows![Column],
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
    ],
};
