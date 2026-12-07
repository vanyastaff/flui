use flui::foundation::TextDirection;
use flui::painting::TextSizing;
use flui::painting::typography::{FontWeight, TextAlign, TextSpan, TextStyle};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;
use crate::pages::widgets::text::text::{ALIGNS, PARAGRAPH};

shows!(RichText);

/// A span at an authored size of 16.
fn span() -> TextSpan {
    TextSpan::styled("Sixteen points", TextStyle::new().with_font_size(16.0))
}

/// A sizing policy as code writes it.
type Sizing = fn() -> TextSizing;

/// The policies an application can name.
const SIZINGS: [(&str, Sizing); 3] = [
    ("default", TextSizing::default),
    ("TextSizing::fixed()", TextSizing::fixed),
    ("TextSizing::linear(1.5)", || {
        TextSizing::linear(1.5).expect("BUG: 1.5 is a finite positive factor")
    }),
];

pub(super) const PAGE: Page = Page {
    slug: "rich-text",
    title: "RichText",
    summary: "Lays out a span tree at its authored sizes, reading no ambient style; an application writes Text::rich.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Beside Text, under a large ambient style",
            build: || {
                DefaultTextStyle::new(
                    TextStyle::new().with_font_size(28.0),
                    stage::cases(
                        240.0,
                        &[("RichText::new", true), ("Text::rich", false)],
                        |raw| {
                            let span = TextSpan::new("Ambient or not");
                            if raw {
                                RichText::new(span).boxed()
                            } else {
                                Text::rich(span).boxed()
                            }
                        },
                    ),
                )
                .boxed()
            },
        },
        Story {
            name: "Every alignment of a wrapped span",
            build: || {
                stage::cases(240.0, &ALIGNS, |align| {
                    RichText::new(TextSpan::new(PARAGRAPH)).align(align).boxed()
                })
            },
        },
        Story {
            name: "Right to left, where Start is the right edge",
            build: || {
                stage::cases(
                    240.0,
                    &[
                        ("TextDirection::Ltr", TextDirection::Ltr),
                        ("TextDirection::Rtl", TextDirection::Rtl),
                    ],
                    |direction| {
                        RichText::new(TextSpan::new(PARAGRAPH))
                            .direction(direction)
                            .align(TextAlign::Start)
                            .boxed()
                    },
                )
            },
        },
        Story {
            name: "A line limit of one",
            build: || {
                stage::left(
                    SizedBox::width(240.0)
                        .child(RichText::new(TextSpan::new(PARAGRAPH)).max_lines(1)),
                )
            },
        },
        Story {
            name: "Each sizing policy",
            build: || {
                stage::cases(240.0, &SIZINGS, |sizing| {
                    RichText::new(span()).text_sizing(sizing()).boxed()
                })
            },
        },
        Story {
            name: "Weights moved by an adjustment, as bold text asks",
            build: || {
                stage::cases(
                    240.0,
                    &[("none", 0), (".font_weight_adjustment(300)", 300)],
                    |adjustment| {
                        RichText::new(TextSpan::styled(
                            "Regular weight",
                            TextStyle::new().with_font_weight(FontWeight::NORMAL),
                        ))
                        .font_weight_adjustment(adjustment)
                        .boxed()
                    },
                )
            },
        },
    ],
};
