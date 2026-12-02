use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(IntrinsicWidth);

pub(super) const PAGE: Page = Page {
    slug: "intrinsic-width",
    title: "IntrinsicWidth",
    summary: "Sizes its child to the width the child would take by itself.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A stretched column as wide as its widest child",
            build: || {
                stage::left(
                    IntrinsicWidth::new().child(
                        Column::new((
                            stage::tile(swatch::SUBJECT, 64.0, 24.0),
                            stage::tile(swatch::OTHER, 144.0, 24.0),
                            SizedBox::height(24.0).child(ColoredBox::new(swatch::SUBJECT)),
                        ))
                        .cross_axis_alignment(CrossAxisAlignment::Stretch),
                    ),
                )
            },
        },
        Story {
            name: "Step widths: none, 64 and 100",
            build: || {
                stage::cases(
                    200.0,
                    &[
                        ("no step width", None),
                        ("step_width(64.0)", Some(64.0)),
                        ("step_width(100.0)", Some(100.0)),
                    ],
                    |step: Option<f64>| {
                        let intrinsic = match step {
                            Some(step) => IntrinsicWidth::new().step_width(step),
                            None => IntrinsicWidth::new(),
                        };
                        stage::left(
                            ColoredBox::new(swatch::GROUND).child(
                                intrinsic.child(
                                    Column::new((
                                        stage::tile(swatch::SUBJECT, 72.0, 24.0),
                                        SizedBox::height(24.0)
                                            .child(ColoredBox::new(swatch::OTHER)),
                                    ))
                                    .cross_axis_alignment(CrossAxisAlignment::Stretch),
                                ),
                            ),
                        )
                    },
                )
            },
        },
    ],
};
