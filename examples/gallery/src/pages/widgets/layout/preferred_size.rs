use flui::geometry::Size;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(PreferredSize);

/// A scaffold 200 by 160 whose bar is a box that says it prefers to be `height` tall.
fn scaffold(height: f64) -> BoxedView {
    stage::left(
        SizedBox::new(200.0, 160.0).child(
            Scaffold::new()
                .app_bar(PreferredSize::new(
                    Size::new(200.0, height),
                    ColoredBox::new(swatch::SUBJECT),
                ))
                .body(ColoredBox::new(swatch::GROUND)),
        ),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "preferred-size",
    title: "PreferredSize",
    summary: "Says what size its child prefers, for a parent that sizes a slot before it lays the child out.",
    shows: SHOWS,
    stories: &[Story {
        name: "A scaffold's bar that prefers a height of 24, 48 and 96",
        build: || {
            stage::cases(
                216.0,
                &[
                    ("Size::new(200.0, 24.0)", 24.0),
                    ("Size::new(200.0, 48.0)", 48.0),
                    ("Size::new(200.0, 96.0)", 96.0),
                ],
                scaffold,
            )
        },
    }],
};
