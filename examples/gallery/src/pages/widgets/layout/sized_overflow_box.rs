use flui::geometry::Size;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(SizedOverflowBox);

/// A row of a box, the overflow box and a box: the neighbours show the size it takes.
fn between(overflow: SizedOverflowBox) -> BoxedView {
    Padding::all(24.0)
        .child(
            Row::new((
                stage::tile(swatch::GROUND, 32.0, 32.0),
                overflow,
                stage::tile(swatch::GROUND, 32.0, 32.0),
            ))
            .main_axis_size(MainAxisSize::Min),
        )
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "sized-overflow-box",
    title: "SizedOverflowBox",
    summary: "Takes a size of its own and lets its child be laid out at another.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "32 by 32 in the row, its child 64 by 64 over the left neighbour and under the right",
            build: || {
                between(
                    SizedOverflowBox::new(Size::new(32.0, 32.0)).child(stage::tile(
                        swatch::SUBJECT,
                        64.0,
                        64.0,
                    )),
                )
            },
        },
        Story {
            name: "64 by 32 in the row, its child 24 by 24 inside it",
            build: || {
                between(
                    SizedOverflowBox::new(Size::new(64.0, 32.0)).child(stage::tile(
                        swatch::SUBJECT,
                        24.0,
                        24.0,
                    )),
                )
            },
        },
        Story {
            name: "Every alignment of a child 56 by 56 in a box 32 by 32",
            build: || {
                stage::cases(176.0, &stage::ALIGNMENTS, |alignment| {
                    between(
                        SizedOverflowBox::new(Size::new(32.0, 32.0))
                            .alignment(alignment)
                            .child(stage::tile(swatch::SUBJECT, 56.0, 56.0)),
                    )
                })
            },
        },
    ],
};
