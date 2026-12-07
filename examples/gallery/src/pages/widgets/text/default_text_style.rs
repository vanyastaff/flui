use flui::painting::typography::{TextAlign, TextStyle};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::widgets::text::text::PARAGRAPH;
use crate::pages::{stage, swatch};

shows!(DefaultTextStyle);

/// Large type in the subject color.
fn ambient() -> TextStyle {
    TextStyle::new()
        .with_font_size(24.0)
        .with_color(swatch::SUBJECT)
}

pub(super) const PAGE: Page = Page {
    slug: "default-text-style",
    title: "DefaultTextStyle",
    summary: "Gives the text below it a style, an alignment and a line limit to fall back on.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Two texts that set no style",
            build: || {
                stage::left(DefaultTextStyle::new(
                    ambient(),
                    Column::new((Text::new("First run"), Text::new("Second run"))),
                ))
            },
        },
        Story {
            name: "A text's own style merged over it field by field",
            build: || {
                stage::left(DefaultTextStyle::new(
                    ambient(),
                    Text::new("Own color, ambient size")
                        .style(TextStyle::new().with_color(swatch::OTHER)),
                ))
            },
        },
        Story {
            name: "An alignment and a line limit the text does not set",
            build: || {
                stage::left(
                    SizedBox::width(240.0).child(
                        DefaultTextStyle::new(TextStyle::new(), Text::new(PARAGRAPH))
                            .text_align(TextAlign::Center)
                            .max_lines(2),
                    ),
                )
            },
        },
        Story {
            name: "The text's own alignment wins",
            build: || {
                stage::left(
                    SizedBox::width(240.0).child(
                        DefaultTextStyle::new(
                            TextStyle::new(),
                            Text::new(PARAGRAPH).align(TextAlign::Right),
                        )
                        .text_align(TextAlign::Center),
                    ),
                )
            },
        },
    ],
};
