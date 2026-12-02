use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Align);

pub(super) const PAGE: Page = Page {
    slug: "align",
    title: "Align",
    summary: "Places its child at an alignment inside itself.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Top left",
            build: || {
                stage::ground(
                    120.0,
                    Align::new(Alignment::TOP_LEFT).child(stage::subject()),
                )
            },
        },
        Story {
            name: "Bottom right",
            build: || {
                stage::ground(
                    120.0,
                    Align::new(Alignment::BOTTOM_RIGHT).child(stage::subject()),
                )
            },
        },
        Story {
            name: "Height factor 2: twice its child's height",
            build: || {
                Align::new(Alignment::CENTER)
                    .height_factor(2.0)
                    .child(stage::subject())
                    .boxed()
            },
        },
        Story {
            name: "Every alignment",
            build: || {
                stage::cases(200.0, &stage::ALIGNMENTS, |alignment| {
                    stage::ground(96.0, Align::new(alignment).child(stage::subject()))
                })
            },
        },
        Story {
            name: "Width and height factors: none, 1.5 and 2",
            build: || {
                stage::cases(
                    160.0,
                    &[
                        ("no factor", None),
                        ("width_factor(1.5).height_factor(1.5)", Some(1.5)),
                        ("width_factor(2.0).height_factor(2.0)", Some(2.0)),
                    ],
                    |factor: Option<f64>| {
                        let align = Align::new(Alignment::BOTTOM_RIGHT);
                        let align = match factor {
                            Some(factor) => align.width_factor(factor).height_factor(factor),
                            None => align,
                        };
                        stage::left(
                            ColoredBox::new(swatch::GROUND).child(align.child(stage::subject())),
                        )
                    },
                )
            },
        },
    ],
};
