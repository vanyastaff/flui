use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;
use crate::pages::widgets::text::selection_area::SelectingAll;

shows!(SelectionContainer);

pub(super) const PAGE: Page = Page {
    slug: "selection-container",
    title: "SelectionContainer",
    summary: "Groups the texts below it inside a selection area, or keeps them out of it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A text kept out of the area by SelectionContainer::disabled",
            build: || {
                stage::left(SelectingAll {
                    build: |controller| {
                        SelectionArea::new(
                            Column::new((
                                Text::new("Selected"),
                                SelectionContainer::disabled(Text::new("Left out")),
                                Text::new("Selected too"),
                            ))
                            .cross_axis_alignment(CrossAxisAlignment::Start),
                        )
                        .controller(controller)
                        .boxed()
                    },
                })
            },
        },
        Story {
            name: "An area of its own inside the part left out",
            build: || {
                stage::left(SelectingAll {
                    build: |controller| {
                        SelectionArea::new(
                            Column::new((
                                Text::new("In the outer area"),
                                SelectionContainer::disabled(SelectionArea::new(Text::new(
                                    "In an inner area only",
                                ))),
                            ))
                            .cross_axis_alignment(CrossAxisAlignment::Start),
                        )
                        .controller(controller)
                        .boxed()
                    },
                })
            },
        },
    ],
};
