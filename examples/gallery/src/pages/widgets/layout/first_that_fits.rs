use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(FirstThatFits);

/// An area `width` by `height` of the ground's color, with `child` at its top left under
/// the area's size as a maximum.
fn area(width: f64, height: f64, child: impl IntoView) -> BoxedView {
    stage::left(
        SizedBox::new(width, height).child(
            ColoredBox::new(swatch::GROUND).child(Align::new(Alignment::TOP_LEFT).child(child)),
        ),
    )
}

/// A box 200 wide, else one 96 wide, both 32 tall, in an area `width` wide.
fn wide_else_narrow(width: f64) -> BoxedView {
    area(
        width,
        48.0,
        FirstThatFits::new((
            stage::tile(swatch::SUBJECT, 200.0, 32.0),
            stage::tile(swatch::OTHER, 96.0, 32.0),
        )),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "first-that-fits",
    title: "FirstThatFits",
    summary: "Shows the first of its children, alternatives in order of preference, that fits.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "The first alternative, 200 wide, fits an area 240 wide",
            build: || wide_else_narrow(240.0),
        },
        Story {
            name: "In an area 160 wide the first does not fit and the second, 96 wide, does",
            build: || wide_else_narrow(160.0),
        },
        Story {
            name: "In an area 64 wide none fits, and the last is shown, 64 wide",
            build: || wide_else_narrow(64.0),
        },
        Story {
            name: "Each FitAxes, a box 100 by 60 before one 80 by 30, in an area 120 by 40",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("FitAxes::Both", FitAxes::Both),
                        ("FitAxes::Horizontal", FitAxes::Horizontal),
                        ("FitAxes::Vertical", FitAxes::Vertical),
                    ],
                    |axes| {
                        area(
                            120.0,
                            40.0,
                            FirstThatFits::new((
                                stage::tile(swatch::SUBJECT, 100.0, 60.0),
                                stage::tile(swatch::OTHER, 80.0, 30.0),
                            ))
                            .axes(axes),
                        )
                    },
                )
            },
        },
    ],
};
