use flui::geometry::{Point, Size};
use flui::painting::paint::Path;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::widgets::clip::triangle;
use crate::pages::{stage, swatch};

shows!(PhysicalShape);

/// A diamond that touches the middle of each edge of a box of `size`.
fn diamond(size: Size) -> Path {
    Path::polygon(&[
        Point::new(size.width / 2.0, 0.0),
        Point::new(size.width, size.height / 2.0),
        Point::new(size.width / 2.0, size.height),
        Point::new(0.0, size.height / 2.0),
    ])
}

/// `shape` on a box 96 by 64, with room around it for its shadow.
fn raised(shape: PhysicalShape) -> BoxedView {
    Padding::all(24.0)
        .child(stage::left(SizedBox::new(96.0, 64.0).child(shape)))
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "physical-shape",
    title: "PhysicalShape",
    summary: "A surface in the shape of a path that casts a shadow as high as its elevation.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A triangle and a diamond of a box 96 by 64 at an elevation of 6",
            build: || {
                Row::new((
                    raised(PhysicalShape::new(triangle, swatch::GROUND).elevation(6.0)),
                    raised(PhysicalShape::new(diamond, swatch::GROUND).elevation(6.0)),
                ))
                .main_axis_size(MainAxisSize::Min)
                .boxed()
            },
        },
        Story {
            name: "The diamond at each elevation",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("PhysicalShape::new(..)", 0.0),
                        (".elevation(2.0)", 2.0),
                        (".elevation(6.0)", 6.0),
                        (".elevation(12.0)", 12.0),
                        (".elevation(24.0)", 24.0),
                    ],
                    |elevation| {
                        raised(PhysicalShape::new(diamond, swatch::GROUND).elevation(elevation))
                    },
                )
            },
        },
        Story {
            name: "The diamond with a fill and a shadow of other colors",
            build: || {
                raised(
                    PhysicalShape::new(diamond, swatch::GROUND)
                        .color(swatch::SUBJECT)
                        .shadow_color(swatch::OTHER)
                        .elevation(12.0),
                )
            },
        },
        Story {
            name: "Each clip behavior of the diamond under a child 144 by 96",
            build: || {
                stage::cases(176.0, &stage::CLIPS, |clip| {
                    raised(
                        PhysicalShape::new(diamond, swatch::GROUND)
                            .elevation(6.0)
                            .clip_behavior(clip)
                            .child(stage::spilling()),
                    )
                })
            },
        },
    ],
};
