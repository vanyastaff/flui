use std::time::Duration;

use flui::geometry::Point;
use flui::painting::styling::MeshGradient;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{motion, stage};

shows!(DriftingMeshGradient);

const NIGHT: Color = Color::rgb(24, 18, 72);
const VIOLET: Color = Color::rgb(116, 58, 214);
const ROSE: Color = Color::rgb(240, 96, 140);
const TEAL: Color = Color::rgb(38, 166, 190);

/// Three rows of three of `colors`, the middle one at `middle`.
fn mesh(colors: [Color; 3], middle: Point<f64>) -> MeshGradient {
    let [a, b, c] = colors;
    MeshGradient::try_even(3, [a, b, c, b, c, a, c, a, b])
        .expect("three rows of three colors")
        .with_point_at(1, 1, middle)
}

pub(super) const PAGE: Page = Page {
    slug: "drifting-mesh-gradient",
    title: "DriftingMeshGradient",
    summary: "Fills its box with a gradient over a grid of points that sways without end, and stands \
              still under reduced motion.",
    shows: SHOWS,
    stories: &[Story {
        name: "Three sways of 7, 11 and 13 seconds: two of the middle point and one of the colors",
        build: || {
            motion::on_demand(|animating| {
                let colors = [NIGHT, VIOLET, ROSE];
                let middle = Point::new(0.5, 0.5);
                let still = DriftingMeshGradient::new(mesh(colors, middle))
                    .child(SizedBox::new(264.0, 176.0));
                stage::left(if animating {
                    still
                        .sway(mesh(colors, Point::new(0.2, 0.55)), Duration::from_secs(7))
                        .sway(mesh(colors, Point::new(0.6, 0.15)), Duration::from_secs(11))
                        .sway(mesh([NIGHT, TEAL, VIOLET], middle), Duration::from_secs(13))
                } else {
                    still
                })
            })
        },
    }],
};
