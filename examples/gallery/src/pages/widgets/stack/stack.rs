use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Stack);

pub(super) const PAGE: Page = Page {
    slug: "stack",
    title: "Stack",
    summary: "Lays its children out over one another.",
    shows: SHOWS,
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
        Story {
            name: "Its children at every alignment",
            build: || {
                stage::cases(200.0, &stage::ALIGNMENTS, |alignment| {
                    stage::left(
                        Stack::new((
                            stage::tile(swatch::GROUND, 144.0, 96.0),
                            stage::tile(swatch::OTHER, 96.0, 64.0),
                            stage::subject(),
                        ))
                        .alignment(alignment),
                    )
                })
            },
        },
        Story {
            name: "Every StackFit, 144 wide exactly and up to 96 tall",
            build: || {
                stage::cases(
                    160.0,
                    &[
                        ("StackFit::Loose", StackFit::Loose),
                        ("StackFit::Expand", StackFit::Expand),
                        ("StackFit::Passthrough", StackFit::Passthrough),
                    ],
                    |fit| {
                        stage::left(
                            ConstrainedBox::new(BoxConstraints::new(144.0, 144.0, 0.0, 96.0))
                                .child(
                                    ColoredBox::new(swatch::GROUND)
                                        .child(Stack::new(vec![stage::subject().boxed()]).fit(fit)),
                                ),
                        )
                    },
                )
            },
        },
        Story {
            name: "Every Clip of a child past the edges",
            build: || {
                stage::cases(
                    160.0,
                    &[
                        ("Clip::None", Clip::None),
                        ("Clip::HardEdge", Clip::HardEdge),
                        ("Clip::AntiAlias", Clip::AntiAlias),
                        ("Clip::AntiAliasWithSaveLayer", Clip::AntiAliasWithSaveLayer),
                    ],
                    |clip| {
                        Padding::all(16.0)
                            .child(stage::left(
                                Stack::new((
                                    stage::tile(swatch::GROUND, 112.0, 64.0),
                                    Positioned::new(stage::subject()).left(88.0).top(-12.0),
                                ))
                                .clip_behavior(clip),
                            ))
                            .boxed()
                    },
                )
            },
        },
    ],
};
