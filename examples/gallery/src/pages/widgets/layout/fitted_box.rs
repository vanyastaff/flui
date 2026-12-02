use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

/// A 96 by 32 box fitted into a 120 by 96 area.
fn fitted(fit: BoxFit) -> BoxedView {
    stage::left(
        SizedBox::new(120.0, 96.0).child(
            ColoredBox::new(swatch::GROUND).child(FittedBox::new().fit(fit).child(stage::tile(
                swatch::SUBJECT,
                96.0,
                32.0,
            ))),
        ),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "fitted-box",
    title: "FittedBox",
    summary: "Scales and positions its child inside itself by a fit.",
    shows: shows![FittedBox],
    stories: &[
        Story {
            name: "Contain: as large as fits",
            build: || fitted(BoxFit::Contain),
        },
        Story {
            name: "Cover: fills the area, clipped by nothing",
            build: || fitted(BoxFit::Cover),
        },
        Story {
            name: "Fill: stretched on both axes",
            build: || fitted(BoxFit::Fill),
        },
    ],
};
