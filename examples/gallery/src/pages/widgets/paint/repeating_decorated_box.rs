use std::f64::consts::TAU;
use std::time::Duration;

use flui::geometry::Offset;
use flui::painting::styling::{
    BorderRadius, BorderRadiusExt, BoxDecoration, BoxShadow, Gradient, SweepGradient,
};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{motion, stage};

shows!(RepeatingDecoratedBox);

const INK: Color = Color::rgb(24, 22, 40);
const ROSE: Color = Color::rgb(240, 96, 140);
const SKY: Color = Color::rgb(84, 176, 250);

/// Dark, in round corners.
fn face(corner: f64) -> impl IntoView {
    let dark =
        BoxDecoration::with_color(INK).set_border_radius(Some(BorderRadius::circular(corner)));
    DecoratedBox::new(dark).child(SizedBox::new(200.0, 88.0))
}

/// A rim of colors turned by so many radians.
fn rim(turned: f64) -> BoxDecoration {
    let sweep = SweepGradient::centered([ROSE, INK, SKY, INK, ROSE]).angles(turned, turned + TAU);
    BoxDecoration::with_gradient(Gradient::Sweep(sweep))
        .set_border_radius(Some(BorderRadius::circular(20.0)))
}

/// A glow that reaches so far.
fn glow(reach: f64) -> BoxDecoration {
    let shadow = BoxShadow::new(SKY, Offset::ZERO, 2.0 * reach, reach / 4.0);
    BoxDecoration::new()
        .set_border_radius(Some(BorderRadius::circular(18.0)))
        .set_box_shadow(Some(vec![shadow]))
}

pub(super) const PAGE: Page = Page {
    slug: "repeating-decorated-box",
    title: "RepeatingDecoratedBox",
    summary: "Moves a decoration between two without end, with no work of the view tree.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A rim of colors turns around a card",
            build: || {
                motion::on_demand(|animating| {
                    let rim =
                        RepeatingDecoratedBox::new(rim(0.0), rim(TAU), Duration::from_secs(4));
                    let card = rim.child(Padding::all(2.0).child(face(18.0)));
                    stage::left(TickerMode::new(card).enabled(animating))
                })
            },
        },
        Story {
            name: "A glow breathes behind a card",
            build: || {
                motion::on_demand(|animating| {
                    let glow =
                        RepeatingDecoratedBox::new(glow(4.0), glow(20.0), Duration::from_secs(3));
                    let card = glow.there_and_back().child(face(18.0));
                    stage::left(TickerMode::new(Padding::all(40.0).child(card)).enabled(animating))
                })
            },
        },
    ],
};
