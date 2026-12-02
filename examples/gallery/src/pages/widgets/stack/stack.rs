use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

pub(super) const PAGE: Page = Page {
    slug: "stack",
    title: "Stack",
    summary: "Lays its children out over one another.",
    shows: shows![Stack],
    stories: &[
        Story {
            name: "Children at the top left, the last on top",
            build: || {
                stage::left(Stack::new((
                    stage::tile(swatch::GROUND, 144.0, 96.0),
                    stage::tile(swatch::OTHER, 96.0, 64.0),
                    stage::subject(),
                )))
            },
        },
        Story {
            name: "Aligned to the center",
            build: || {
                stage::left(
                    Stack::new((
                        stage::tile(swatch::GROUND, 144.0, 96.0),
                        stage::tile(swatch::OTHER, 96.0, 64.0),
                        stage::subject(),
                    ))
                    .alignment(Alignment::CENTER),
                )
            },
        },
    ],
};
