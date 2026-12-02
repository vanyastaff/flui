use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(IntrinsicHeight);

pub(super) const PAGE: Page = Page {
    slug: "intrinsic-height",
    title: "IntrinsicHeight",
    summary: "Sizes its child to the height the child would take by itself.",
    shows: SHOWS,
    stories: &[Story {
        name: "A stretched row as tall as its tallest child",
        build: || {
            IntrinsicHeight::new()
                .child(
                    Row::new((
                        stage::tile(swatch::SUBJECT, 48.0, 32.0),
                        stage::tile(swatch::OTHER, 48.0, 80.0),
                        SizedBox::width(48.0).child(ColoredBox::new(swatch::SUBJECT)),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch),
                )
                .boxed()
        },
    }],
};
