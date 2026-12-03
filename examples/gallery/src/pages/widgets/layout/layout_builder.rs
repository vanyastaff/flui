use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(LayoutBuilder);

/// A builder that writes the width it is given and shows a row while that is 200 or more,
/// and a column below it.
fn adaptive() -> LayoutBuilder {
    LayoutBuilder::new(|_ctx, constraints| {
        let boxes = (
            stage::tile(swatch::SUBJECT, 56.0, 24.0),
            stage::tile(swatch::OTHER, 56.0, 24.0),
        );
        let caption = Text::new(format!("max width {}", constraints.max_width));
        if constraints.max_width >= 200.0 {
            Column::new((caption, Row::new(boxes).spacing(8.0)))
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .boxed()
        } else {
            Column::new((caption, Column::new(boxes).spacing(8.0)))
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .boxed()
        }
    })
}

pub(super) const PAGE: Page = Page {
    slug: "layout-builder",
    title: "LayoutBuilder",
    summary: "Builds its child from the constraints its parent gives it.",
    shows: SHOWS,
    stories: &[Story {
        name: "One builder in areas 240, 200 and 120 wide",
        build: || {
            stage::cases(
                256.0,
                &[
                    ("SizedBox::width(240.0)", 240.0),
                    ("SizedBox::width(200.0)", 200.0),
                    ("SizedBox::width(120.0)", 120.0),
                ],
                |width| {
                    stage::left(
                        SizedBox::width(width)
                            .child(ColoredBox::new(swatch::GROUND).child(adaptive())),
                    )
                },
            )
        },
    }],
};
