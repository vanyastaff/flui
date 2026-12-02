use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Expanded);

pub(super) const PAGE: Page = Page {
    slug: "expanded",
    title: "Expanded",
    summary: "Makes a child of a row or column fill the space that is left.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "One expanded child between two fixed ones",
            build: || {
                stage::ground(
                    64.0,
                    Row::new((
                        stage::subject(),
                        Expanded::new(ColoredBox::new(swatch::OTHER)),
                        stage::subject(),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch),
                )
            },
        },
        Story {
            name: "Flex 1 and flex 2 share the row one to two",
            build: || {
                stage::ground(
                    64.0,
                    Row::new((
                        Expanded::new(ColoredBox::new(swatch::SUBJECT)),
                        Expanded::new(ColoredBox::new(swatch::OTHER)).flex(2),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch),
                )
            },
        },
        Story {
            name: "The middle child at flex 1, 2 and 3 beside two at flex 1",
            build: || {
                stage::cases(
                    360.0,
                    &[("flex(1)", 1), ("flex(2)", 2), ("flex(3)", 3)],
                    |flex| {
                        stage::ground(
                            64.0,
                            Row::new((
                                Expanded::new(ColoredBox::new(swatch::SUBJECT)),
                                Expanded::new(ColoredBox::new(swatch::OTHER)).flex(flex),
                                Expanded::new(ColoredBox::new(swatch::SUBJECT)),
                            ))
                            .cross_axis_alignment(CrossAxisAlignment::Stretch),
                        )
                    },
                )
            },
        },
    ],
};
