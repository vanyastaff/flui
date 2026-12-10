use std::f64::consts::PI;

use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::widgets::text::editable_text::{Build, Field};
use crate::pages::{stage, swatch};

shows!(Transform3d);

/// A field as the card holds it.
const FIELD: Build = |wiring| {
    EditableText::new(wiring.controller, wiring.focus)
        .semantic_label("Name on the card")
        .boxed()
};

/// A card of live widgets: a button and a field on the other swatch color.
fn card() -> BoxedView {
    ColoredBox::new(swatch::OTHER)
        .child(
            Padding::all(12.0).child(
                Column::new((
                    RawButton::new(Text::new("Press")).on_pressed(|_ctx| {}),
                    Field {
                        text: "Tilted",
                        build: FIELD,
                        echoes: false,
                    },
                ))
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0),
            ),
        )
        .boxed()
}

/// `turn` around the card, 280 by 150, centred on a ground 220 tall.
fn turned(turn: Transform3d) -> BoxedView {
    stage::ground(
        220.0,
        Center::new().child(SizedBox::new(280.0, 150.0).child(turn.child(card()))),
    )
}

/// `turn` around the marked subject, centred on a ground 120 tall.
fn marked(turn: Transform3d) -> BoxedView {
    stage::ground(
        120.0,
        Center::new().child(turn.child(stage::marked(64.0, 64.0))),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "transform-3d",
    title: "Transform3d",
    summary: "Turns its live child about X, Y and Z under a perspective camera; layout does not change.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A card of live widgets turned 35 degrees about Y, the camera 800 px away",
            build: || {
                turned(
                    Transform3d::new()
                        .rotation_y(35.0_f64.to_radians())
                        .perspective(800.0),
                )
            },
        },
        Story {
            name: "Tipped back 30 degrees about X, the camera 600 px away",
            build: || {
                turned(
                    Transform3d::new()
                        .rotation_x(-30.0_f64.to_radians())
                        .perspective(600.0),
                )
            },
        },
        Story {
            name: "Each axis alone, the camera 400 px away",
            build: || {
                stage::cases(
                    160.0,
                    &[
                        (".rotation_x(0.7)", (0.7, 0.0, 0.0)),
                        (".rotation_y(0.7)", (0.0, 0.7, 0.0)),
                        (".rotation_z(0.7)", (0.0, 0.0, 0.7)),
                        (
                            ".rotation_x(0.7).rotation_y(0.7).rotation_z(0.7)",
                            (0.7, 0.7, 0.7),
                        ),
                    ],
                    |(x, y, z): (f64, f64, f64)| {
                        marked(
                            Transform3d::new()
                                .rotation_x(x)
                                .rotation_y(y)
                                .rotation_z(z)
                                .perspective(400.0),
                        )
                    },
                )
            },
        },
        Story {
            name: "Past a quarter turn: the back shows, mirrored",
            build: || {
                marked(
                    Transform3d::new()
                        .rotation_y(PI * 160.0 / 180.0)
                        .perspective(400.0),
                )
            },
        },
    ],
};
