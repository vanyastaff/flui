use flui::geometry::Rect;
use flui::prelude::*;
use flui::rendering::objects::Oval;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(ClipOval);

pub(super) const PAGE: Page = Page {
    slug: "clip-oval",
    title: "ClipOval",
    summary: "Clips its child to the ellipse that fits its box.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A child 144 by 96 in a box 96 by 64: the ellipse of the box",
            build: || stage::window(ClipOval::new().child(stage::spilling())),
        },
        Story {
            name: "A square box 64 by 64: a circle",
            build: || {
                stage::window(stage::left(
                    SizedBox::new(64.0, 64.0).child(ClipOval::new().child(stage::spilling())),
                ))
            },
        },
        Story {
            name: "A clipper: the ellipse in the left 48 by 64 of the box",
            build: || {
                stage::window(
                    ClipOval::new()
                        .clipper(Oval::from_rect(Rect::from_ltwh(0.0, 0.0, 48.0, 64.0)))
                        .child(stage::spilling()),
                )
            },
        },
        Story {
            name: "Each clip behavior of the ellipse",
            build: || {
                stage::cases(176.0, &stage::CLIPS, |clip| {
                    stage::window(ClipOval::new().clip_behavior(clip).child(stage::spilling()))
                })
            },
        },
    ],
};
