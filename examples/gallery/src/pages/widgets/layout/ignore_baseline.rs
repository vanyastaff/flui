use flui::painting::typography::TextStyle;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(IgnoreBaseline);

/// A row that lines its children up on their baselines: a small word, then `second`.
fn on_baselines(second: BoxedView) -> BoxedView {
    stage::ground(
        104.0,
        Row::new((Text::new("Small"), second))
            .cross_axis_alignment(CrossAxisAlignment::Baseline)
            .text_baseline(TextBaseline::Alphabetic)
            .spacing(8.0),
    )
}

fn large() -> Text {
    Text::new("Large").style(TextStyle::new().with_font_size(32.0))
}

pub(super) const PAGE: Page = Page {
    slug: "ignore-baseline",
    title: "IgnoreBaseline",
    summary: "Hides its child's baseline from a parent that lines children up on theirs.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Two words on their baselines",
            build: || on_baselines(large().boxed()),
        },
        Story {
            name: "The large word's baseline ignored: it sits at the top of the row",
            build: || on_baselines(IgnoreBaseline::new().child(large()).boxed()),
        },
    ],
};
