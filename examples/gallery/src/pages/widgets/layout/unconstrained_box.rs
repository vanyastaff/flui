use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(UnconstrainedBox);

pub(super) const PAGE: Page = Page {
    slug: "unconstrained-box",
    title: "UnconstrainedBox",
    summary: "Lets its child take its own size, whatever the parent asks.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A 48 by 48 box in an area that would stretch it",
            build: || stage::ground(96.0, UnconstrainedBox::new().child(stage::subject())),
        },
        Story {
            name: "At the top left",
            build: || {
                stage::ground(
                    96.0,
                    UnconstrainedBox::new()
                        .alignment(Alignment::TOP_LEFT)
                        .child(stage::subject()),
                )
            },
        },
        Story {
            name: "Its child at every alignment",
            build: || {
                stage::cases(200.0, &stage::ALIGNMENTS, |alignment| {
                    stage::ground(
                        96.0,
                        UnconstrainedBox::new()
                            .alignment(alignment)
                            .child(stage::subject()),
                    )
                })
            },
        },
        Story {
            name: "Each constrained axis on a 160 by 48 box in a 144 wide area, painted past it",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("no constrained axis", None),
                        ("constrained_axis(Axis::Horizontal)", Some(Axis::Horizontal)),
                        ("constrained_axis(Axis::Vertical)", Some(Axis::Vertical)),
                    ],
                    |axis: Option<Axis>| {
                        let unconstrained = match axis {
                            Some(axis) => UnconstrainedBox::new().constrained_axis(axis),
                            None => UnconstrainedBox::new(),
                        };
                        stage::left(SizedBox::new(144.0, 96.0).child(
                            ColoredBox::new(swatch::GROUND).child(
                                unconstrained.child(stage::tile(swatch::SUBJECT, 160.0, 48.0)),
                            ),
                        ))
                    },
                )
            },
        },
    ],
};
