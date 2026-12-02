use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(FittedBox);

/// A 96 by 32 box fitted into a 120 by 96 area, painted past it.
fn fitted(fit: BoxFit) -> BoxedView {
    fitted_box(fit, Clip::None, 96.0, 32.0)
}

/// A `width` by `height` box fitted into a 120 by 96 area and clipped by
/// `clip`.
fn fitted_box(fit: BoxFit, clip: Clip, width: f64, height: f64) -> BoxedView {
    stage::left(
        SizedBox::new(120.0, 96.0).child(
            ColoredBox::new(swatch::GROUND).child(
                FittedBox::new().fit(fit).clip(clip).child(stage::tile(
                    swatch::SUBJECT,
                    width,
                    height,
                )),
            ),
        ),
    )
}

/// Every fit, as code names it.
const FITS: [(&str, BoxFit); 7] = [
    ("BoxFit::Fill", BoxFit::Fill),
    ("BoxFit::Contain", BoxFit::Contain),
    ("BoxFit::Cover", BoxFit::Cover),
    ("BoxFit::FitWidth", BoxFit::FitWidth),
    ("BoxFit::FitHeight", BoxFit::FitHeight),
    ("BoxFit::None", BoxFit::None),
    ("BoxFit::ScaleDown", BoxFit::ScaleDown),
];

pub(super) const PAGE: Page = Page {
    slug: "fitted-box",
    title: "FittedBox",
    summary: "Scales and positions its child inside itself by a fit.",
    shows: SHOWS,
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
        Story {
            name: "Every BoxFit of a 96 by 32 box, clipped to the area",
            build: || {
                stage::cases(136.0, &FITS, |fit| {
                    fitted_box(fit, Clip::HardEdge, 96.0, 32.0)
                })
            },
        },
        Story {
            name: "Every BoxFit of a 200 by 48 box, clipped to the area",
            build: || {
                stage::cases(136.0, &FITS, |fit| {
                    fitted_box(fit, Clip::HardEdge, 200.0, 48.0)
                })
            },
        },
        Story {
            name: "Its child at every alignment, fit to contain",
            build: || {
                stage::cases(200.0, &stage::ALIGNMENTS, |alignment| {
                    stage::left(
                        SizedBox::new(120.0, 96.0).child(
                            ColoredBox::new(swatch::GROUND).child(
                                FittedBox::new()
                                    .fit(BoxFit::Contain)
                                    .alignment(alignment)
                                    .child(stage::tile(swatch::SUBJECT, 96.0, 32.0)),
                            ),
                        ),
                    )
                })
            },
        },
        Story {
            name: "Every Clip of a box wider than the area, not scaled",
            build: || {
                stage::cases(
                    136.0,
                    &[
                        ("Clip::None", Clip::None),
                        ("Clip::HardEdge", Clip::HardEdge),
                        ("Clip::AntiAlias", Clip::AntiAlias),
                        ("Clip::AntiAliasWithSaveLayer", Clip::AntiAliasWithSaveLayer),
                    ],
                    |clip| {
                        stage::left(
                            SizedBox::new(120.0, 96.0).child(
                                ColoredBox::new(swatch::GROUND).child(
                                    FittedBox::new()
                                        .fit(BoxFit::None)
                                        .clip(clip)
                                        .child(stage::tile(swatch::OTHER, 160.0, 64.0)),
                                ),
                            ),
                        )
                    },
                )
            },
        },
    ],
};
