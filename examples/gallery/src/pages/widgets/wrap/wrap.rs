use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

/// Seven boxes, more than one run holds at the page's width.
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

pub(super) const PAGE: Page = Page {
    slug: "wrap",
    title: "Wrap",
    summary: "Lays its children out in runs, starting a new run when one is full.",
    shows: shows![Wrap],
    stories: &[
        Story {
            name: "Runs from the start",
            build: || Wrap::new(boxes()).boxed(),
        },
        Story {
            name: "8 between children and between runs, runs centered",
            build: || {
                Wrap::new(boxes())
                    .spacing(8.0)
                    .run_spacing(8.0)
                    .alignment(WrapAlignment::Center)
                    .boxed()
            },
        },
    ],
};
