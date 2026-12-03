use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;
use crate::pages::widgets::text::selection_area::SelectingAll;

shows!(SelectionContainer);

pub(super) const PAGE: Page = Page {
    slug: "selection-container",
    title: "SelectionContainer",
    summary: "Keeps the texts below it out of the selection area around it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A text kept out of the area by SelectionContainer::disabled",
            build: || {
                stage::left(SelectingAll {
                    content: || {
                        Column::new((
                            Text::new("Selected"),
                            SelectionContainer::disabled(Text::new("Left out")),
                            Text::new("Selected too"),
                        ))
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .boxed()
                    },
                    configure: |area| area,
                })
            },
        },
        Story {
            name: "An area of its own inside the part left out",
            build: || {
                stage::left(SelectingAll {
                    content: || {
                        Column::new((
                            Text::new("In the outer area"),
                            SelectionContainer::disabled(SelectionArea::new(Text::new(
                                "In an inner area only",
                            ))),
                        ))
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .boxed()
                    },
                    configure: |area| area,
                })
            },
        },
    ],
};
