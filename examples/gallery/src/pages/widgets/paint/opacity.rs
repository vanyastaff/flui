use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(Opacity);

pub(super) const PAGE: Page = Page {
    slug: "opacity",
    title: "Opacity",
    summary: "Paints its child partly clear, and at zero not at all.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A box 48 by 48 on the ground from opaque to clear",
            build: || {
                stage::cases(
                    136.0,
                    &[
                        ("Opacity::new(1.0)", 1.0),
                        ("Opacity::new(0.75)", 0.75),
                        ("Opacity::new(0.5)", 0.5),
                        ("Opacity::new(0.25)", 0.25),
                        ("Opacity::new(0.0)", 0.0),
                    ],
                    |opacity| {
                        stage::ground(
                            72.0,
                            Center::new().child(Opacity::new(opacity).child(stage::subject())),
                        )
                    },
                )
            },
        },
        Story {
            name: "At zero the child keeps its place in the row",
            build: || {
                stage::ground(
                    72.0,
                    Row::new((
                        stage::subject(),
                        Opacity::new(0.0).child(stage::subject()),
                        stage::subject(),
                    ))
                    .spacing(8.0),
                )
            },
        },
        Story {
            name: "A text at zero, left out of what a screen reader reads and kept in it",
            build: || {
                stage::cases(
                    280.0,
                    &[
                        ("always_include_semantics(false)", false),
                        ("always_include_semantics(true)", true),
                    ],
                    |include| {
                        let label = if include {
                            "Unseen and read aloud"
                        } else {
                            "Unseen and not read"
                        };
                        stage::ground(
                            48.0,
                            Center::new().child(
                                Opacity::new(0.0)
                                    .always_include_semantics(include)
                                    .child(Text::new(label)),
                            ),
                        )
                    },
                )
            },
        },
    ],
};
