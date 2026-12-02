use super::clip_rrect::RADII;
use crate::page::{Page, Story};
use crate::pages::stage;

shows!(ClipRSuperellipse);

pub(super) const PAGE: Page = Page {
    slug: "clip-rsuperellipse",
    title: "ClipRSuperellipse",
    summary: "Clips its child to its box with corners that curve into the edges gradually.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "The same radius of 28 as circular arcs and as a superellipse",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("ClipRRect::circular(28.0)", false),
                        ("ClipRSuperellipse::circular(28.0)", true),
                    ],
                    |superellipse| {
                        if superellipse {
                            stage::window(
                                ClipRSuperellipse::circular(28.0).child(stage::spilling()),
                            )
                        } else {
                            stage::window(
                                flui::widgets::ClipRRect::circular(28.0).child(stage::spilling()),
                            )
                        }
                    },
                )
            },
        },
        Story {
            name: "No radius set: a plain rectangle",
            build: || stage::window(ClipRSuperellipse::new().child(stage::spilling())),
        },
        Story {
            name: "Each way to give the corners of the superellipse",
            build: || {
                stage::cases(176.0, &RADII, |radii| {
                    stage::window(
                        ClipRSuperellipse::new()
                            .border_radius(radii())
                            .child(stage::spilling()),
                    )
                })
            },
        },
        Story {
            name: "Each clip behavior of the superellipse",
            build: || {
                stage::cases(176.0, &stage::CLIPS, |clip| {
                    stage::window(
                        ClipRSuperellipse::circular(28.0)
                            .clip_behavior(clip)
                            .child(stage::spilling()),
                    )
                })
            },
        },
    ],
};
