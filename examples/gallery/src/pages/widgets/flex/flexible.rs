use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Flexible);

pub(super) const PAGE: Page = Page {
    slug: "flexible",
    title: "Flexible",
    summary: "Lets a child of a row or column take up to a share of the space left.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Loose: a 96 wide box keeps its width inside its share",
            build: || {
                stage::ground(
                    64.0,
                    Row::new((
                        Flexible::new(stage::tile(swatch::SUBJECT, 96.0, 48.0)),
                        Flexible::new(stage::tile(swatch::OTHER, 96.0, 48.0)),
                    )),
                )
            },
        },
        Story {
            name: "Tight: the same boxes fill their shares",
            build: || {
                stage::ground(
                    64.0,
                    Row::new((
                        Flexible::new(stage::tile(swatch::SUBJECT, 96.0, 48.0)).fit(FlexFit::Tight),
                        Flexible::new(stage::tile(swatch::OTHER, 96.0, 48.0)).fit(FlexFit::Tight),
                    )),
                )
            },
        },
        Story {
            name: "Every FlexFit at flex 1 and 3",
            build: || {
                stage::cases(
                    360.0,
                    &[
                        ("FlexFit::Loose, flex(3)", FlexFit::Loose),
                        ("FlexFit::Tight, flex(3)", FlexFit::Tight),
                    ],
                    |fit| {
                        stage::ground(
                            64.0,
                            Row::new((
                                Flexible::new(stage::tile(swatch::SUBJECT, 400.0, 48.0)).fit(fit),
                                Flexible::new(stage::tile(swatch::OTHER, 96.0, 48.0))
                                    .fit(fit)
                                    .flex(3),
                            )),
                        )
                    },
                )
            },
        },
    ],
};
