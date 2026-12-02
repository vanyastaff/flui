use flui::prelude::*;

use crate::page::{Page, Story};

shows!(FilledButton);

pub(super) const PAGE: Page = Page {
    slug: "filled-button",
    title: "FilledButton",
    summary: "The button for the main action of a screen.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Enabled",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(FilledButton::new(Text::new("Save")).on_pressed(|_ctx| {}))
                    .boxed()
            },
        },
        Story {
            name: "Tonal",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(FilledButton::tonal(Text::new("Save a draft")).on_pressed(|_ctx| {}))
                    .boxed()
            },
        },
        Story {
            name: "Disabled: no press handler",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(FilledButton::new(Text::new("Nothing to save")))
                    .boxed()
            },
        },
    ],
};
