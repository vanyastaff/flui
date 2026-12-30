use flui::painting::typography::{TextOverflow, TextStyle};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::widgets::text::text::PARAGRAPH;
use crate::pages::{stage, swatch};

shows!(DefaultTextLimits);

/// `content` in a column where [`PARAGRAPH`] wraps.
fn in_column(content: impl IntoView) -> BoxedView {
    stage::left(SizedBox::width(240.0).child(content)).boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "default-text-limits",
    title: "DefaultTextLimits",
    summary: "Limits the lines of the texts below it, whatever styles stand between.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "One line and an ellipsis, through a style in between",
            build: || {
                let styled = DefaultTextStyle::new(
                    TextStyle::new().with_color(swatch::SUBJECT),
                    Column::new((Text::new(PARAGRAPH), Text::new("A text that fits"))),
                );
                in_column(DefaultTextLimits::new(1, TextOverflow::Ellipsis, styled))
            },
        },
        Story {
            name: "A text that names a limit keeps it and takes the other",
            build: || {
                let own = Text::new(PARAGRAPH).max_lines(2);
                in_column(DefaultTextLimits::new(1, TextOverflow::MiddleEllipsis, own))
            },
        },
    ],
};
