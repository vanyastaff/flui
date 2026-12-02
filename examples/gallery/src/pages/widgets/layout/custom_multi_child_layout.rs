use flui::geometry::{Offset, Size};
use flui::prelude::*;
use flui::rendering::RenderResult;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(CustomMultiChildLayout, LayoutId);

/// Lays the child named `body` out first and the child named `badge` at no more than the body,
/// then places the badge over the body's top right corner, `overlap` of it outside the body.
#[derive(Debug)]
struct Badged {
    overlap: f64,
}

impl MultiChildLayoutDelegate for Badged {
    fn perform_layout(
        &self,
        context: &mut dyn MultiChildLayoutContext,
        size: Size,
    ) -> RenderResult<()> {
        let room = Size::new(size.width - self.overlap, size.height - self.overlap);
        let body = context.layout_child("body", BoxConstraints::loose(room))?;
        context.position_child("body", Offset::new(0.0, self.overlap));
        if context.has_child("badge") {
            let badge = context.layout_child("badge", BoxConstraints::loose(body))?;
            context.position_child(
                "badge",
                Offset::new(body.width - badge.width + self.overlap, 0.0),
            );
        }
        Ok(())
    }

    fn should_relayout(&self, _old_delegate: &dyn MultiChildLayoutDelegate) -> bool {
        true
    }
}

fn body() -> LayoutId {
    LayoutId::new("body", stage::tile(swatch::SUBJECT, 96.0, 56.0))
}

fn badge() -> LayoutId {
    LayoutId::new("badge", stage::tile(swatch::OTHER, 24.0, 24.0))
}

/// `layout` in an area 160 by 96.
fn in_area(layout: impl IntoView) -> BoxedView {
    stage::left(SizedBox::new(160.0, 96.0).child(ColoredBox::new(swatch::GROUND).child(layout)))
}

pub(super) const PAGE: Page = Page {
    slug: "custom-multi-child-layout",
    title: "CustomMultiChildLayout",
    summary: "Lays out and places children a delegate knows by the id each LayoutId gives.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A badge over the corner of a body, 0, 8 and 12 of it outside",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("Badged { overlap: 0.0 }", 0.0),
                        ("Badged { overlap: 8.0 }", 8.0),
                        ("Badged { overlap: 12.0 }", 12.0),
                    ],
                    |overlap| {
                        in_area(CustomMultiChildLayout::new(
                            Badged { overlap },
                            (body(), badge()),
                        ))
                    },
                )
            },
        },
        Story {
            name: "The children are found by id, not by order: the badge listed first",
            build: || {
                in_area(CustomMultiChildLayout::new(
                    Badged { overlap: 8.0 },
                    (badge(), body()),
                ))
            },
        },
        Story {
            name: "The delegate asks whether a child is there: a body with no badge",
            build: || {
                in_area(CustomMultiChildLayout::new(
                    Badged { overlap: 8.0 },
                    (body(),),
                ))
            },
        },
    ],
};
