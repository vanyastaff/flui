use flui::geometry::Size;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Flow);

/// A flow 120 by 40 whose children are 40 by 40, each painted `step` to the right of the one
/// before it. The children are moved when they are painted, not laid out again.
#[derive(Debug)]
struct Fanned {
    step: f64,
}

impl FlowDelegate for Fanned {
    fn size(&self, _constraints: BoxConstraints) -> Size {
        Size::new(120.0, 40.0)
    }

    fn constraints_for_child(&self, _index: usize, _constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::tight(Size::new(40.0, 40.0))
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        let mut x = 0.0;
        for index in 0..context.child_count() {
            context.paint_child(index, Matrix4::translation(x, 0.0, 0.0));
            x += self.step;
        }
    }

    fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
        true
    }
}

/// Four boxes of alternating colors.
fn boxes() -> Vec<BoxedView> {
    [
        swatch::SUBJECT,
        swatch::OTHER,
        swatch::SUBJECT,
        swatch::OTHER,
    ]
    .into_iter()
    .map(|color| ColoredBox::new(color).boxed())
    .collect::<Vec<BoxedView>>()
}

/// `flow` over the area it takes, 120 by 40, with room to its right.
fn over_its_area(flow: Flow) -> BoxedView {
    stage::left(SizedBox::new(224.0, 40.0).child(stage::left(Stack::new((
        stage::tile(swatch::GROUND, 120.0, 40.0),
        flow,
    )))))
}

pub(super) const PAGE: Page = Page {
    slug: "flow",
    title: "Flow",
    summary: "Sizes its children once and lets a delegate move each one when it is painted.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Four children, each 0, 24 and 40 to the right of the one before",
            build: || {
                stage::cases(
                    240.0,
                    &[
                        ("Fanned { step: 0.0 }", 0.0),
                        ("Fanned { step: 24.0 }", 24.0),
                        ("Fanned { step: 40.0 }", 40.0),
                    ],
                    |step| {
                        over_its_area(Flow::new(Fanned { step }, boxes()).clip_behavior(Clip::None))
                    },
                )
            },
        },
        Story {
            name: "Every Clip of a fourth child painted past the flow's 120",
            build: || {
                stage::cases(
                    240.0,
                    &[
                        ("Clip::None", Clip::None),
                        ("Clip::HardEdge", Clip::HardEdge),
                        ("Clip::AntiAlias", Clip::AntiAlias),
                        ("Clip::AntiAliasWithSaveLayer", Clip::AntiAliasWithSaveLayer),
                    ],
                    |clip| {
                        over_its_area(Flow::new(Fanned { step: 40.0 }, boxes()).clip_behavior(clip))
                    },
                )
            },
        },
    ],
};
