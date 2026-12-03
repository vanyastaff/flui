use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(ColoredBox);

pub(super) const PAGE: Page = Page {
    slug: "colored-box",
    title: "ColoredBox",
    summary: "Fills its box with one color, behind its child.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Around a child 48 by 48 with a padding of 12: the box takes the size of its child",
            build: || {
                stage::left(
                    ColoredBox::new(swatch::GROUND)
                        .child(Padding::all(12.0).child(stage::subject())),
                )
            },
        },
        Story {
            name: "No child: the color fills the area it is given, here 160 by 48",
            build: || {
                stage::left(SizedBox::new(160.0, 48.0).child(ColoredBox::new(swatch::SUBJECT)))
            },
        },
        Story {
            name: "Edges smoothed and not, the box turned by a twentieth of a turn",
            build: || {
                stage::cases(
                    176.0,
                    &[("anti_alias(true)", true), ("anti_alias(false)", false)],
                    |smooth| {
                        stage::ground(
                            96.0,
                            Center::new().child(
                                Transform::rotation(std::f64::consts::TAU / 20.0)
                                    .child(SizedBox::new(72.0, 40.0).child(
                                        ColoredBox::new(swatch::SUBJECT).anti_alias(smooth),
                                    )),
                            ),
                        )
                    },
                )
            },
        },
    ],
};
