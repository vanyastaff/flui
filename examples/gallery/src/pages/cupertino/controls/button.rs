use flui::cupertino::CupertinoButton;
use flui::prelude::*;

use crate::page::{Page, Story};

pub(super) const PAGE: Page = Page {
    slug: "cupertino-button",
    title: "CupertinoButton",
    summary: "An iOS-style button: plain, tinted or filled.",
    shows: shows![CupertinoButton],
    stories: &[
        Story {
            name: "Plain",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoButton::new(Text::new("Edit")).on_pressed(|_ctx| {}))
                    .boxed()
            },
        },
        Story {
            name: "Tinted",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoButton::tinted(Text::new("Add to list")).on_pressed(|_ctx| {}))
                    .boxed()
            },
        },
        Story {
            name: "Filled",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoButton::filled(Text::new("Continue")).on_pressed(|_ctx| {}))
                    .boxed()
            },
        },
        Story {
            name: "Disabled: no press handler",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoButton::filled(Text::new("Nothing to continue")))
                    .boxed()
            },
        },
    ],
};
