use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(IndexedStack);

/// Three boxes of different sizes, of which the stack shows the one at `index`.
fn showing(index: Option<usize>) -> BoxedView {
    stage::left(
        ColoredBox::new(swatch::GROUND).child(
            IndexedStack::new((
                stage::tile(swatch::SUBJECT, 144.0, 48.0),
                stage::tile(swatch::OTHER, 96.0, 96.0),
                stage::tile(swatch::SUBJECT, 48.0, 48.0),
            ))
            .index(index),
        ),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "indexed-stack",
    title: "IndexedStack",
    summary: "A stack that shows one child and is sized for all of them.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Index 0",
            build: || showing(Some(0)),
        },
        Story {
            name: "Index 1",
            build: || showing(Some(1)),
        },
        Story {
            name: "No index: nothing is shown, the size stays",
            build: || showing(None),
        },
        Story {
            name: "The last child at every alignment",
            build: || {
                stage::cases(200.0, &stage::ALIGNMENTS, |alignment| {
                    stage::left(
                        ColoredBox::new(swatch::GROUND).child(
                            IndexedStack::new((
                                stage::tile(swatch::SUBJECT, 144.0, 48.0),
                                stage::tile(swatch::OTHER, 96.0, 96.0),
                                stage::tile(swatch::SUBJECT, 48.0, 48.0),
                            ))
                            .index(Some(2))
                            .alignment(alignment),
                        ),
                    )
                })
            },
        },
    ],
};
