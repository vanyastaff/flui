use flui::geometry::Offset;
use flui::painting::styling::Shadow;
use flui::prelude::*;
use flui::widgets::{IconThemeData, SymbolEffect};

use super::icon::heart;
use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(IconTheme);

/// A theme as code writes it.
type Theme = fn() -> IconThemeData;

/// Three icons under `theme`.
fn themed(theme: IconThemeData) -> BoxedView {
    stage::left(IconTheme::new(
        theme,
        Row::new((Icon::new(heart()), Icon::new(heart()), Icon::new(heart()))).spacing(8.0),
    ))
}

/// Each part of an icon theme by itself, over the fallback, but its symbol effect, which plays
/// at a press in a story of its own.
const PARTS: [(&str, Theme); 10] = [
    ("IconThemeData::fallback()", IconThemeData::fallback),
    (".size(36.0)", || IconThemeData::fallback().size(36.0)),
    (".color(..)", || {
        IconThemeData::fallback().color(swatch::OTHER)
    }),
    (".opacity(0.4)", || IconThemeData::fallback().opacity(0.4)),
    (".fill(1.0)", || IconThemeData::fallback().fill(1.0)),
    (".weight(700.0)", || IconThemeData::fallback().weight(700.0)),
    (".grade(200.0)", || IconThemeData::fallback().grade(200.0)),
    (".optical_size(48.0)", || {
        IconThemeData::fallback().optical_size(48.0)
    }),
    (".shadows(..)", || {
        IconThemeData::fallback().shadows(vec![Shadow::new(
            Color::rgba(0, 0, 0, 128),
            Offset::new(2.0, 2.0),
            2.0,
        )])
    }),
    (".apply_text_scaling(true)", || {
        IconThemeData::fallback().apply_text_scaling(true)
    }),
];

pub(super) const PAGE: Page = Page {
    slug: "icon-theme",
    title: "IconTheme",
    summary: "Sets the size, color and font axes of the icons below it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Each part of an icon theme over three icons",
            build: || stage::cases(240.0, &PARTS, |theme| themed(theme())),
        },
        Story {
            name: "An icon's own size and color win over the theme",
            build: || {
                stage::left(IconTheme::new(
                    IconThemeData::fallback().size(36.0).color(swatch::OTHER),
                    Row::new((
                        Icon::new(heart()),
                        Icon::new(heart()).size(18.0).color(swatch::SUBJECT),
                    ))
                    .spacing(8.0),
                ))
            },
        },
        Story {
            name: "A symbol effect of the theme, which every icon under it plays",
            build: || {
                stage::on_press("Bounce the themed icons", |presses| {
                    themed(
                        IconThemeData::fallback()
                            .symbol_effect(SymbolEffect::bounce().on_change(presses)),
                    )
                })
            },
        },
    ],
};
