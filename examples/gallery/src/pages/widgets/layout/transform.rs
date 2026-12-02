use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

/// A transformed box over the place layout gave it, which stays the ground color.
fn transformed(transform: Transform) -> BoxedView {
    stage::ground(
        120.0,
        Center::new()
            .child(ColoredBox::new(swatch::OTHER).child(transform.child(stage::subject()))),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "transform",
    title: "Transform",
    summary: "Paints its child through a matrix; layout does not change.",
    shows: shows![Transform],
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
    ],
};
