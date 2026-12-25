use flui::painting::typography::TextStyle;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Mask);

/// A box of each swatch color, side by side: the content every mask here cuts.
fn content() -> BoxedView {
    Row::new((
        stage::tile(swatch::SUBJECT, 60.0, 40.0).boxed(),
        stage::tile(swatch::OTHER, 60.0, 40.0).boxed(),
    ))
    .main_axis_size(MainAxisSize::Min)
    .boxed()
}

/// A mask as code writes it.
type Shape = fn() -> BoxedView;

const MASKS: [(&str, Shape); 4] = [
    ("Text", || {
        Center::new()
            .child(Text::new("Masked").style(TextStyle::new().with_font_size(28.0)))
            .boxed()
    }),
    ("ClipOval over a box", || {
        ClipOval::new().child(ColoredBox::new(swatch::LINE)).boxed()
    }),
    ("Opacity(0.4) over a box", || {
        Opacity::new(0.4)
            .child(ColoredBox::new(swatch::LINE))
            .boxed()
    }),
    ("a mask that draws nothing", || SizedBox::shrink().boxed()),
];

pub(super) const PAGE: Page = Page {
    slug: "mask",
    title: "Mask",
    summary: "Shows its child through the alpha of another widget.",
    shows: SHOWS,
    stories: &[Story {
        name: "Two boxes through a word, an oval, a half-clear box and nothing",
        build: || {
            stage::cases(264.0, &MASKS, |shape| {
                stage::left(Mask::new(shape()).child(content()))
            })
        },
    }],
};
