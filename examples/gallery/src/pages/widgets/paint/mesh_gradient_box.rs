use flui::geometry::Point;
use flui::painting::styling::{GradientColorSpace, MeshGradient};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(MeshGradientBox);

const DUSK: Color = Color::rgb(58, 28, 130);
const ROSE: Color = Color::rgb(240, 96, 140);
const SAND: Color = Color::rgb(255, 214, 150);
const SKY: Color = Color::rgb(84, 176, 250);

/// Three rows of three colors, the middle one at `middle`.
fn sky(middle: Point<f64>) -> MeshGradient {
    let rows = [DUSK, SKY, DUSK, ROSE, SAND, SKY, SKY, ROSE, DUSK];
    MeshGradient::try_even(3, rows)
        .expect("three rows of three colors")
        .with_point_at(1, 1, middle)
}

fn filled(mesh: MeshGradient) -> BoxedView {
    stage::left(SizedBox::new(264.0, 176.0).child(MeshGradientBox::new(mesh)))
}

pub(super) const PAGE: Page = Page {
    slug: "mesh-gradient-box",
    title: "MeshGradientBox",
    summary: "Fills its box with colors that flow between the points of a grid, behind its child.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Nine points: the middle one at its even place, and moved up and to the left",
            build: || {
                stage::cases(
                    264.0,
                    &[
                        ("in the middle", Point::new(0.5, 0.5)),
                        ("at 0.3, 0.25", Point::new(0.3, 0.25)),
                    ],
                    |middle| filled(sky(middle)),
                )
            },
        },
        Story {
            name: "Around a child with a padding of 24: the box takes the size of its child",
            build: || {
                stage::left(
                    MeshGradientBox::new(sky(Point::new(0.6, 0.4)))
                        .child(Padding::all(24.0).child(stage::subject())),
                )
            },
        },
        Story {
            name: "Two rows of two, blended in each color space",
            build: || {
                stage::cases(
                    264.0,
                    &[
                        ("GradientColorSpace::Oklab", GradientColorSpace::Oklab),
                        (
                            "GradientColorSpace::LinearSrgb",
                            GradientColorSpace::LinearSrgb,
                        ),
                        ("GradientColorSpace::Srgb", GradientColorSpace::Srgb),
                    ],
                    |space| {
                        let corners = [
                            Color::rgb(0, 90, 255),
                            Color::rgb(255, 230, 0),
                            swatch::SUBJECT,
                            Color::rgb(230, 30, 60),
                        ];
                        let mesh = MeshGradient::try_even(2, corners)
                            .expect("two rows of two colors")
                            .in_color_space(space);
                        filled(mesh)
                    },
                )
            },
        },
    ],
};
