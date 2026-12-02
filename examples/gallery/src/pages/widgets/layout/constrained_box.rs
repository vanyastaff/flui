use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(ConstrainedBox);

pub(super) const PAGE: Page = Page {
    slug: "constrained-box",
    title: "ConstrainedBox",
    summary: "Adds constraints to the ones its parent gives its child.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A minimum of 120 by 64 around a 48 by 48 box",
            build: || {
                stage::left(
                    ColoredBox::new(swatch::GROUND).child(
                        ConstrainedBox::new(BoxConstraints::new(
                            120.0,
                            f64::INFINITY,
                            64.0,
                            f64::INFINITY,
                        ))
                        .child(
                            Align::new(Alignment::TOP_LEFT)
                                .width_factor(1.0)
                                .height_factor(1.0)
                                .child(stage::subject()),
                        ),
                    ),
                )
            },
        },
        Story {
            name: "A maximum of 32 by 32 on a 48 by 48 box",
            build: || {
                stage::left(
                    ConstrainedBox::new(BoxConstraints::new(0.0, 32.0, 0.0, 32.0))
                        .child(stage::subject()),
                )
            },
        },
    ],
};
