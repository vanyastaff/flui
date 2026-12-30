use flui::prelude::*;
use flui::widgets::RawButton;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(RawTooltip);

/// A button 44 by 44 with no words of its own.
fn button() -> RawButton {
    RawButton::new(SizedBox::square(44.0).child(ColoredBox::new(swatch::SUBJECT)))
        .on_pressed(|_ctx| {})
}

pub(super) const PAGE: Page = Page {
    slug: "raw-tooltip",
    title: "RawTooltip",
    summary: "Words that show beside a view while the user is on it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Along a toolbar the next shows without a wait",
            build: || {
                stage::left(
                    Row::new((
                        RawTooltip::new("Cut", button()),
                        RawTooltip::new("Copy", button()),
                        RawTooltip::new("Paste", button()),
                    ))
                    .spacing(8.0),
                )
            },
        },
        Story {
            name: "A look of its own",
            build: || {
                stage::left(RawTooltip::new("Delete", button()).look(|words, _ctx| {
                    ColoredBox::new(swatch::GROUND)
                        .child(Padding::new(EdgeInsets::all(8.0)).child(Text::new(words)))
                }))
            },
        },
    ],
};
