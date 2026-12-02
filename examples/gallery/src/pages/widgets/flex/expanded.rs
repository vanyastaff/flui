use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

pub(super) const PAGE: Page = Page {
    slug: "expanded",
    title: "Expanded",
    summary: "Makes a child of a row or column fill the space that is left.",
    shows: shows![Expanded],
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
                    )),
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
                    )),
                )
            },
        },
    ],
};
