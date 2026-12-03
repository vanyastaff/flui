use flui::geometry::Rect;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(ClipRect);

pub(super) const PAGE: Page = Page {
    slug: "clip-rect",
    title: "ClipRect",
    summary: "Paints only the part of its child that lies inside its box.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A child 144 by 96 in a box 96 by 64, as it is and under the clip",
            build: || {
                stage::cases(
                    176.0,
                    &[("no clip", false), ("ClipRect::new()", true)],
                    |clipped| {
                        if clipped {
                            stage::window(ClipRect::new().child(stage::spilling()))
                        } else {
                            stage::window(stage::spilling())
                        }
                    },
                )
            },
        },
        Story {
            name: "Each clip behavior of the rectangle",
            build: || {
                stage::cases(176.0, &stage::CLIPS, |clip| {
                    stage::window(ClipRect::new().clip_behavior(clip).child(stage::spilling()))
                })
            },
        },
        Story {
            name: "A clipper: the rectangle from 16, 16 to 64, 48 of the box",
            build: || {
                stage::window(
                    ClipRect::new()
                        .clipper(Rect::from_ltrb(16.0, 16.0, 64.0, 48.0))
                        .child(stage::spilling()),
                )
            },
        },
    ],
};
