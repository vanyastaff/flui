use flui::painting::BoxShape;
use flui::painting::styling::{BorderRadius, BorderRadiusExt};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(PhysicalModel);

/// A surface of the ground's color.
fn surface() -> PhysicalModel {
    PhysicalModel::new(swatch::GROUND)
}

pub(super) const PAGE: Page = Page {
    slug: "physical-model",
    title: "PhysicalModel",
    summary: "A surface of one color and shape that casts a shadow as high as its elevation.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A surface 96 by 64 at each elevation",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("PhysicalModel::new(..)", 0.0),
                        (".elevation(2.0)", 2.0),
                        (".elevation(6.0)", 6.0),
                        (".elevation(12.0)", 12.0),
                        (".elevation(24.0)", 24.0),
                    ],
                    |elevation| stage::window(surface().elevation(elevation)),
                )
            },
        },
        Story {
            name: "Each shape of the surface at an elevation of 6",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("BoxShape::Rectangle", BoxShape::Rectangle),
                        ("BoxShape::Circle", BoxShape::Circle),
                    ],
                    |shape| stage::window(surface().elevation(6.0).shape(shape)),
                )
            },
        },
        Story {
            name: "Corners of 16 on the rectangle at an elevation of 6",
            build: || {
                stage::window(
                    surface()
                        .elevation(6.0)
                        .border_radius(BorderRadius::circular(16.0)),
                )
            },
        },
        Story {
            name: "A fill and a shadow of other colors",
            build: || {
                stage::window(
                    surface()
                        .color(swatch::SUBJECT)
                        .shadow_color(swatch::OTHER)
                        .elevation(12.0),
                )
            },
        },
        Story {
            name: "Each clip behavior of a round cornered surface under a child 144 by 96",
            build: || {
                stage::cases(176.0, &stage::CLIPS, |clip| {
                    stage::window(
                        surface()
                            .elevation(6.0)
                            .border_radius(BorderRadius::circular(16.0))
                            .clip_behavior(clip)
                            .child(stage::spilling()),
                    )
                })
            },
        },
    ],
};
