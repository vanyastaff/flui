use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

pub(super) const PAGE: Page = Page {
    slug: "spacer",
    title: "Spacer",
    summary: "An empty child of a row or column that takes the space left.",
    shows: shows![Spacer],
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
    ],
};
