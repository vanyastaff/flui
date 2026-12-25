use flui::painting::paint::BlendMode;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(BlendGroup);

/// Two boxes that overlap, the second half clear: what a group blends as one picture.
fn picture() -> BoxedView {
    Stack::new((
        Positioned::new(stage::tile(swatch::SUBJECT, 48.0, 48.0))
            .left(8.0)
            .top(4.0)
            .boxed(),
        Positioned::new(Opacity::new(0.5).child(stage::tile(swatch::OTHER, 48.0, 48.0)))
            .left(36.0)
            .top(16.0)
            .boxed(),
    ))
    .boxed()
}

/// `group` over a page of two halves, inside a clip of its own: a mode that changes what is
/// behind a clear pixel fills the nearest one.
fn on_page(group: BoxedView) -> BoxedView {
    let page = stage::tile(swatch::LINE, 64.0, 72.0);
    stage::left(
        SizedBox::new(128.0, 72.0).child(ClipRect::new().child(Stack::new((
            Positioned::new(page).left(0.0).top(0.0).boxed(),
            Positioned::fill(group).boxed(),
        )))),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "blend-group",
    title: "BlendGroup",
    summary: "Composites what its child paints as one group, with a blend mode and an opacity.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Two boxes over a page, in every blend mode",
            build: || {
                stage::cases(264.0, &stage::BLEND_MODES, |mode: BlendMode| {
                    on_page(BlendGroup::new(mode).child(picture()).boxed())
                })
            },
        },
        Story {
            name: "The same group multiplied at three opacities",
            build: || {
                stage::cases(
                    264.0,
                    &[
                        (".opacity(1.0)", 1.0),
                        (".opacity(0.5)", 0.5),
                        (".opacity(0.0)", 0.0),
                    ],
                    |opacity| {
                        on_page(
                            BlendGroup::new(BlendMode::Multiply)
                                .opacity(opacity)
                                .child(picture())
                                .boxed(),
                        )
                    },
                )
            },
        },
        Story {
            name: "A box that multiplies: over the page, and over its own group alone",
            build: || {
                let multiplied = || {
                    BlendGroup::new(BlendMode::Multiply)
                        .child(picture())
                        .boxed()
                };
                stage::cases(
                    264.0,
                    &[("in the page", false), ("in a SrcOver group", true)],
                    |isolated| {
                        on_page(if isolated {
                            BlendGroup::new(BlendMode::SrcOver)
                                .child(multiplied())
                                .boxed()
                        } else {
                            multiplied()
                        })
                    },
                )
            },
        },
    ],
};
