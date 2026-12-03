use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(OverflowBox);

/// `overflow` in an area 96 by 64, with room around the area for a child that leaves it.
fn in_area(overflow: OverflowBox) -> BoxedView {
    Padding::all(24.0)
        .child(stage::left(
            SizedBox::new(96.0, 64.0).child(ColoredBox::new(swatch::GROUND).child(overflow)),
        ))
        .boxed()
}

/// A box that takes the largest size it may.
fn filling() -> ColoredBox {
    ColoredBox::new(swatch::SUBJECT)
}

pub(super) const PAGE: Page = Page {
    slug: "overflow-box",
    title: "OverflowBox",
    summary: "Lays its child out under constraints of its own, so the child may be larger than the box.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A maximum of 128 by 96 in an area 96 by 64: the child overflows on every side",
            build: || {
                in_area(
                    OverflowBox::new()
                        .max_width(128.0)
                        .max_height(96.0)
                        .child(filling()),
                )
            },
        },
        Story {
            name: "A maximum of 48 by 32: the child is smaller than the area",
            build: || {
                in_area(
                    OverflowBox::new()
                        .max_width(48.0)
                        .max_height(32.0)
                        .child(filling()),
                )
            },
        },
        Story {
            name: "A minimum of 128 by 96 under a child 24 by 24",
            build: || {
                in_area(
                    OverflowBox::new()
                        .min_width(128.0)
                        .min_height(96.0)
                        .max_width(128.0)
                        .max_height(96.0)
                        .child(stage::tile(swatch::SUBJECT, 24.0, 24.0)),
                )
            },
        },
        Story {
            name: "Every alignment of a child 128 by 96",
            build: || {
                stage::cases(176.0, &stage::ALIGNMENTS, |alignment| {
                    in_area(
                        OverflowBox::new()
                            .max_width(128.0)
                            .max_height(96.0)
                            .alignment(alignment)
                            .child(filling()),
                    )
                })
            },
        },
        Story {
            name: "Each OverflowBoxFit under a loose area, the child 48 by 32",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        ("OverflowBoxFit::Max", OverflowBoxFit::Max),
                        ("OverflowBoxFit::DeferToChild", OverflowBoxFit::DeferToChild),
                    ],
                    |fit| {
                        stage::ground(
                            64.0,
                            stage::left(ColoredBox::new(swatch::OTHER).child(
                                OverflowBox::new().fit(fit).child(
                                    Padding::all(4.0).child(stage::tile(
                                        swatch::SUBJECT,
                                        48.0,
                                        32.0,
                                    )),
                                ),
                            )),
                        )
                    },
                )
            },
        },
    ],
};
