use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Transform);

/// A transformed box over the place layout gave it, which stays the second swatch color.
fn transformed(transform: Transform) -> BoxedView {
    stage::ground(
        120.0,
        Center::new().child(
            ColoredBox::new(swatch::OTHER).child(transform.child(stage::marked(48.0, 48.0))),
        ),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "transform",
    title: "Transform",
    summary: "Paints its child through a matrix; layout does not change.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Translated by 32, 16",
            build: || transformed(Transform::translate(32.0, 16.0)),
        },
        Story {
            name: "Scaled by 1.5 about its center",
            build: || transformed(Transform::scale(1.5, 1.5).alignment(Alignment::CENTER)),
        },
        Story {
            name: "Rotated by an eighth of a turn about its center",
            build: || {
                transformed(
                    Transform::rotation(std::f64::consts::FRAC_PI_4).alignment(Alignment::CENTER),
                )
            },
        },
        Story {
            name: "An eighth of a turn about every alignment",
            build: || {
                stage::cases(200.0, &stage::ALIGNMENTS, |alignment| {
                    transformed(
                        Transform::rotation(std::f64::consts::FRAC_PI_4).alignment(alignment),
                    )
                })
            },
        },
        Story {
            name: "Scales about the center, a mirror included",
            build: || {
                stage::cases(
                    160.0,
                    &[
                        ("Transform::scale(0.5, 0.5)", (0.5, 0.5)),
                        ("Transform::scale(1.0, 1.0)", (1.0, 1.0)),
                        ("Transform::scale(1.5, 1.5)", (1.5, 1.5)),
                        ("Transform::scale(2.0, 0.5)", (2.0, 0.5)),
                        ("Transform::scale(-1.0, 1.0)", (-1.0, 1.0)),
                    ],
                    |(sx, sy)| transformed(Transform::scale(sx, sy).alignment(Alignment::CENTER)),
                )
            },
        },
    ],
};
