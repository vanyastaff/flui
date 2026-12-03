use flui::prelude::*;
use flui::widgets::SelectionStyle;

use crate::page::{Page, Story};
use crate::pages::widgets::text::selection_area::{SelectingAll, two_texts};
use crate::pages::{stage, swatch};

shows!(DefaultSelectionStyle);

pub(super) const PAGE: Page = Page {
    slug: "default-selection-style",
    title: "DefaultSelectionStyle",
    summary: "Gives the selection areas and fields below it their highlight colors.",
    shows: SHOWS,
    stories: &[Story {
        name: "An area that sets no colors of its own",
        build: || {
            stage::left(DefaultSelectionStyle::new(
                SelectionStyle::new(swatch::OTHER, swatch::GROUND),
                SelectingAll {
                    build: |controller| {
                        SelectionArea::new(two_texts())
                            .controller(controller)
                            .boxed()
                    },
                },
            ))
        },
    }],
};
