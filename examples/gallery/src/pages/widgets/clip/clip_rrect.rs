use crate::page::{Page, Story};
use crate::pages::stage;

shows!(ClipRRect);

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
            name: "Every constructor of the radii of the rounded rectangle",
            build: || {
                stage::cases(176.0, &stage::RADII, |radii| {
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
