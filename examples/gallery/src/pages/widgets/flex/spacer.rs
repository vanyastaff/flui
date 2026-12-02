use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Spacer);

pub(super) const PAGE: Page = Page {
    slug: "spacer",
    title: "Spacer",
    summary: "An empty child of a row or column that takes the space left.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Between two boxes",
            build: || {
                stage::ground(
                    64.0,
                    Row::new((stage::subject(), Spacer::new(), stage::subject())),
                )
            },
        },
        Story {
            name: "Flex 1 before and flex 3 after the middle box",
            build: || {
                stage::ground(
                    64.0,
                    Row::new((
                        Spacer::new(),
                        stage::tile(swatch::OTHER, 48.0, 48.0),
                        Spacer::new().flex(3),
                    )),
                )
            },
        },
        Story {
            name: "A spacer at flex 1, 2 and 3 before one at flex 1",
            build: || {
                stage::cases(
                    360.0,
                    &[("flex(1)", 1), ("flex(2)", 2), ("flex(3)", 3)],
                    |flex| {
                        stage::ground(
                            64.0,
                            Row::new((
                                Spacer::new().flex(flex),
                                stage::tile(swatch::OTHER, 48.0, 48.0),
                                Spacer::new(),
                            )),
                        )
                    },
                )
            },
        },
    ],
};
