use flui::prelude::*;
use flui::widgets::{IconData, SymbolEffect};

use crate::page::{Page, Story};
use crate::pages::{motion, stage, swatch};

shows!(Icon);

/// The heart of the Material icon font.
pub(in crate::pages::widgets) fn heart() -> IconData {
    IconData::new(0xE87D).with_font_family("Material Icons")
}

pub(super) const PAGE: Page = Page {
    slug: "icon",
    title: "Icon",
    summary: "Draws one glyph of an icon font, square, at the size and color of the icon theme.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A glyph of the Material icon font at the theme's size and color",
            build: || stage::left(Icon::new(heart())),
        },
        Story {
            name: "Sizes of 16, 24, 36 and 48",
            build: || {
                stage::cases(
                    96.0,
                    &[
                        (".size(16.0)", 16.0),
                        (".size(24.0)", 24.0),
                        (".size(36.0)", 36.0),
                        (".size(48.0)", 48.0),
                    ],
                    |size| stage::left(Icon::new(heart()).size(size)),
                )
            },
        },
        Story {
            name: "A color of its own",
            build: || stage::left(Icon::new(heart()).size(36.0).color(swatch::OTHER)),
        },
        Story {
            name: "No glyph: an empty square that keeps the icon's place",
            build: || {
                stage::ground(
                    48.0,
                    Row::new((stage::subject(), Icon::none().size(36.0), stage::subject())),
                )
            },
        },
        Story {
            name: "A label a screen reader reads in place of the glyph",
            build: || stage::left(Icon::new(heart()).size(36.0).semantic_label("Favorite")),
        },
        Story {
            name: "Effects that repeat while active: a pulse, a breath and a turn",
            build: || {
                // Stopped, the icons carry no effect: an effect turned inactive finishes the
                // cycle under way, and a stopped story draws a page that is still.
                motion::on_demand(|on| {
                    let effects = [
                        SymbolEffect::pulse().active(on),
                        SymbolEffect::breathe().active(on),
                        SymbolEffect::rotate().active(on),
                    ];
                    Row::new(
                        effects
                            .into_iter()
                            .map(|effect| {
                                let icon = Icon::new(heart()).size(36.0);
                                if on { icon.symbol_effect(effect) } else { icon }.boxed()
                            })
                            .collect::<Vec<BoxedView>>(),
                    )
                    .spacing(24.0)
                    .boxed()
                })
            },
        },
    ],
};
