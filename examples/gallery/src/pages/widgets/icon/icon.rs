use flui::prelude::*;
use std::num::NonZeroU32;

use flui::widgets::{IconData, Speed, SymbolEffect};

use crate::page::{Page, Story};
use crate::pages::{motion, stage, swatch};

shows!(Icon);

/// The heart of the Material icon font.
pub(in crate::pages::widgets) fn heart() -> IconData {
    IconData::new(0xE87D).with_font_family("Material Icons")
}

/// The star of the Material icon font.
fn star() -> IconData {
    IconData::new(0xE838).with_font_family("Material Icons")
}

/// The heart, 36 square, playing `effect`.
fn playing(effect: SymbolEffect) -> BoxedView {
    Icon::new(heart()).size(36.0).symbol_effect(effect).boxed()
}

/// One-shot effects, each played once per press.
type OneShot = fn(u64) -> SymbolEffect;

/// Every one-shot effect, and the repeat and speed a one-shot effect takes.
const ONE_SHOTS: [(&str, OneShot); 6] = [
    ("bounce().on_change(..)", |presses| {
        SymbolEffect::bounce().on_change(presses)
    }),
    ("wiggle().on_change(..)", |presses| {
        SymbolEffect::wiggle().on_change(presses)
    }),
    ("rotate().on_change(..)", |presses| {
        SymbolEffect::rotate().on_change(presses)
    }),
    (".repeat(3)", |presses| {
        SymbolEffect::bounce()
            .on_change(presses)
            .repeat(NonZeroU32::new(3).expect("BUG: 3 is not zero"))
    }),
    (".speed(2.0)", |presses| {
        SymbolEffect::bounce()
            .on_change(presses)
            .speed(Speed::try_new(2.0).expect("BUG: 2 is a finite positive speed"))
    }),
    (".speed(0.5)", |presses| {
        SymbolEffect::bounce()
            .on_change(presses)
            .speed(Speed::try_new(0.5).expect("BUG: 0.5 is a finite positive speed"))
    }),
];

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
            name: "Every one-shot effect, played once at each press",
            build: || {
                stage::on_press("Play the one-shot effects", |presses| {
                    stage::cases(200.0, &ONE_SHOTS, |effect| playing(effect(presses)))
                })
            },
        },
        Story {
            name: "Transitions: appearing on mount, and appearing and disappearing in turn",
            build: || {
                stage::on_press("Show or hide", |presses| {
                    let odd = presses % 2 == 1;
                    stage::cases(
                        320.0,
                        &[
                            ("appear(), mounted at each odd press", true),
                            (
                                ".animate_on_appear(false), appear() and disappear() in turn",
                                false,
                            ),
                        ],
                        |mounted| match (mounted, odd) {
                            (true, true) => playing(SymbolEffect::appear()),
                            (true, false) => SizedBox::new(36.0, 36.0).boxed(),
                            (false, false) => {
                                playing(SymbolEffect::appear().animate_on_appear(false))
                            }
                            (false, true) => {
                                playing(SymbolEffect::disappear().animate_on_appear(false))
                            }
                        },
                    )
                })
            },
        },
        Story {
            name: "A glyph replaced by another at each press",
            build: || {
                stage::on_press("Switch the glyph", |presses| {
                    let glyph = if presses % 2 == 0 { heart() } else { star() };
                    stage::left(
                        Icon::new(glyph)
                            .size(36.0)
                            .symbol_effect(SymbolEffect::replace().animate_on_appear(false)),
                    )
                })
            },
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
