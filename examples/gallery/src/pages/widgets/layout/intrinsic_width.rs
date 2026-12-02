use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

pub(super) const PAGE: Page = Page {
    slug: "intrinsic-width",
    title: "IntrinsicWidth",
    summary: "Sizes its child to the width the child would take by itself.",
    shows: shows![IntrinsicWidth],
    stories: &[Story {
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
    }],
};
