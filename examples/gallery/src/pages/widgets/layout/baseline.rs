use flui::painting::typography::TextStyle;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(Baseline);

/// Letters 24 high, its baseline `distance` below the top of an area 72 tall.
fn word(distance: f64, baseline: TextBaseline) -> BoxedView {
    stage::ground(
        72.0,
        stage::left(
            Baseline::new(distance, baseline)
                .child(Text::new("Hxgy").style(TextStyle::new().with_font_size(24.0))),
        ),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "baseline",
    title: "Baseline",
    summary: "Places its child so that the child's baseline is at a distance below its own top.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "The baseline 24, 40 and 56 below the top",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        ("Baseline::new(24.0, ..)", 24.0),
                        ("Baseline::new(40.0, ..)", 40.0),
                        ("Baseline::new(56.0, ..)", 56.0),
                    ],
                    |distance| word(distance, TextBaseline::Alphabetic),
                )
            },
        },
        Story {
            name: "Each TextBaseline, 40 below the top",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        ("TextBaseline::Alphabetic", TextBaseline::Alphabetic),
                        ("TextBaseline::Ideographic", TextBaseline::Ideographic),
                    ],
                    |baseline| word(40.0, baseline),
                )
            },
        },
    ],
};
