use flui::geometry::Radius;
use flui::painting::styling::{BorderRadius, BorderRadiusExt};

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(ClipRRect);

/// Radii as code writes them.
type Radii = fn() -> BorderRadius;

/// Each way the corners of a rounded rectangle are given.
pub(super) const RADII: [(&str, Radii); 5] = [
    ("BorderRadius::circular(8.0)", || {
        BorderRadius::circular(8.0)
    }),
    ("BorderRadius::circular(32.0)", || {
        BorderRadius::circular(32.0)
    }),
    ("BorderRadius::elliptical(40.0, 12.0)", || {
        BorderRadius::elliptical(40.0, 12.0)
    }),
    (
        "BorderRadius::vertical(circular(24.0), circular(0.0))",
        || BorderRadius::vertical(Radius::circular(24.0), Radius::circular(0.0)),
    ),
    ("BorderRadius::top_left_only(circular(32.0))", || {
        BorderRadius::top_left_only(Radius::circular(32.0))
    }),
];

pub(super) const PAGE: Page = Page {
    slug: "clip-rrect",
    title: "ClipRRect",
    summary: "Clips its child to its box with rounded corners.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A child 144 by 96 in a box 96 by 64, each corner a quarter circle of 16",
            build: || stage::window(ClipRRect::circular(16.0).child(stage::spilling())),
        },
        Story {
            name: "No radius set: the corners stay square",
            build: || stage::window(ClipRRect::new().child(stage::spilling())),
        },
        Story {
            name: "Each way to give the corners of the rounded rectangle",
            build: || {
                stage::cases(176.0, &RADII, |radii| {
                    stage::window(
                        ClipRRect::new()
                            .border_radius(radii())
                            .child(stage::spilling()),
                    )
                })
            },
        },
        Story {
            name: "Each clip behavior of the rounded rectangle",
            build: || {
                stage::cases(176.0, &stage::CLIPS, |clip| {
                    stage::window(
                        ClipRRect::circular(16.0)
                            .clip_behavior(clip)
                            .child(stage::spilling()),
                    )
                })
            },
        },
    ],
};
