use flui::prelude::*;

use crate::page::{Page, Story};

shows!(ElevatedButton);

pub(super) const PAGE: Page = Page {
    slug: "elevated-button",
    title: "ElevatedButton",
    summary: "A button lifted off a surface that has no other separation.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Enabled",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(ElevatedButton::new(Text::new("Open")).on_pressed(|_ctx| {}))
                    .boxed()
            },
        },
        Story {
            name: "Disabled: no press handler",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(ElevatedButton::new(Text::new("Nothing to open")))
                    .boxed()
            },
        },
    ],
};
