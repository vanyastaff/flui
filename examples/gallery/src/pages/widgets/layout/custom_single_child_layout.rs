use flui::geometry::{Offset, Size};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(CustomSingleChildLayout);

/// Lets its child take at most half the area on each axis and places it `inset` in from the
/// area's bottom right corner.
#[derive(Debug)]
struct BottomRight {
    inset: f64,
}

impl SingleChildLayoutDelegate for BottomRight {
    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        let area = constraints.biggest();
        BoxConstraints::loose(Size::new(area.width / 2.0, area.height / 2.0))
    }

    fn position_for_child(&self, size: Size, child_size: Size) -> Offset {
        Offset::new(
            size.width - child_size.width - self.inset,
            size.height - child_size.height - self.inset,
        )
    }

    fn should_relayout(&self, _old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        true
    }
}

/// `layout` in an area 160 by 96.
fn in_area(layout: CustomSingleChildLayout) -> BoxedView {
    stage::left(SizedBox::new(160.0, 96.0).child(ColoredBox::new(swatch::GROUND).child(layout)))
}

pub(super) const PAGE: Page = Page {
    slug: "custom-single-child-layout",
    title: "CustomSingleChildLayout",
    summary: "Sizes itself, constrains its child and places it as a delegate says.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A delegate that keeps its child in the bottom right, 0, 8 and 24 in",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("BottomRight { inset: 0.0 }", 0.0),
                        ("BottomRight { inset: 8.0 }", 8.0),
                        ("BottomRight { inset: 24.0 }", 24.0),
                    ],
                    |inset| {
                        in_area(
                            CustomSingleChildLayout::new(BottomRight { inset })
                                .child(stage::subject()),
                        )
                    },
                )
            },
        },
        Story {
            name: "The same delegate halves a child that asks for the whole area",
            build: || {
                in_area(
                    CustomSingleChildLayout::new(BottomRight { inset: 8.0 })
                        .child(ColoredBox::new(swatch::OTHER)),
                )
            },
        },
        Story {
            name: "CenterLayoutDelegate",
            build: || {
                in_area(CustomSingleChildLayout::new(CenterLayoutDelegate).child(stage::subject()))
            },
        },
        Story {
            name: "AspectRatioDelegate at 2 to 1 and at 1 to 2",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("AspectRatioDelegate::new(2.0)", 2.0),
                        ("AspectRatioDelegate::new(0.5)", 0.5),
                    ],
                    |ratio| {
                        in_area(
                            CustomSingleChildLayout::new(AspectRatioDelegate::new(ratio))
                                .child(ColoredBox::new(swatch::SUBJECT)),
                        )
                    },
                )
            },
        },
    ],
};
