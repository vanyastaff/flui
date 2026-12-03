use std::time::Duration;

use flui::painting::typography::{FontWeight, TextAlign, TextStyle};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::widgets::text::text::PARAGRAPH;
use crate::pages::{motion, stage, swatch};

shows!(AnimatedDefaultTextStyle);

/// Text under an animated style, which each press switches to the other of two styles.
fn switching(presses: u64) -> BoxedView {
    let style = if presses % 2 == 1 {
        TextStyle::new()
            .with_font_size(32.0)
            .with_font_weight(FontWeight::BOLD)
            .with_color(swatch::SUBJECT)
    } else {
        TextStyle::new()
            .with_font_size(16.0)
            .with_color(swatch::LINE)
    };
    SizedBox::height(48.0)
        .child(
            AnimatedDefaultTextStyle::new(style, Text::new("Inbox"))
                .duration(Duration::from_millis(600)),
        )
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "animated-default-text-style",
    title: "AnimatedDefaultTextStyle",
    summary: "Gives the text below it a style, and animates to each new style it is given.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Size, weight and color animated at a press",
            build: || motion::on_press(switching),
        },
        Story {
            name: "An alignment and a line limit, applied at once",
            build: || {
                stage::left(
                    SizedBox::width(240.0).child(
                        AnimatedDefaultTextStyle::new(TextStyle::new(), Text::new(PARAGRAPH))
                            .text_align(TextAlign::Center)
                            .max_lines(2),
                    ),
                )
            },
        },
    ],
};
