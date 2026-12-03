use std::rc::Rc;

use flui::animation::{Animation, ConstantAnimation};
use flui::material::AnimatedIcons;
use flui::prelude::*;
use flui::widgets::{AnimatedIconData, PathEffect, Speed, SymbolEffect};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(AnimatedIcon);

/// An animated icon as code names it.
type Icons = fn() -> AnimatedIconData;

/// Pairs of the Material set.
const PAIRS: [(&str, Icons); 4] = [
    ("AnimatedIcons::ADD_EVENT", || AnimatedIcons::ADD_EVENT),
    ("AnimatedIcons::ARROW_MENU", || AnimatedIcons::ARROW_MENU),
    ("AnimatedIcons::CLOSE_MENU", || AnimatedIcons::CLOSE_MENU),
    ("AnimatedIcons::ELLIPSIS_SEARCH", || {
        AnimatedIcons::ELLIPSIS_SEARCH
    }),
];

/// `data` held at `progress`, 36 square.
fn at(data: AnimatedIconData, progress: f64) -> AnimatedIcon {
    AnimatedIcon::new(data, ConstantAnimation::new(progress)).size(36.0)
}

/// The paths drawn off at odd presses and on again at even ones; none played before the first.
fn drawn(presses: u64, speed: Speed) -> BoxedView {
    let icon = at(AnimatedIcons::ARROW_MENU, 0.0);
    match presses {
        0 => icon.boxed(),
        odd if odd % 2 == 1 => icon
            .path_effect(PathEffect::draw_off().speed(speed))
            .boxed(),
        _ => icon.path_effect(PathEffect::draw_on().speed(speed)).boxed(),
    }
}

pub(super) const PAGE: Page = Page {
    slug: "animated-icon",
    title: "AnimatedIcon",
    summary: "Draws an icon that turns into another as its animation runs from 0 to 1.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Pairs of the Material set at progress 0, 0.5 and 1",
            build: || {
                stage::cases(272.0, &PAIRS, |data| {
                    stage::left(
                        Row::new((at(data(), 0.0), at(data(), 0.5), at(data(), 1.0))).spacing(16.0),
                    )
                })
            },
        },
        Story {
            name: "A color of its own and a label for a screen reader",
            build: || {
                stage::left(
                    at(AnimatedIcons::ARROW_MENU, 0.5)
                        .color(swatch::OTHER)
                        .semantic_label("Menu"),
                )
            },
        },
        Story {
            name: "Two icons driven by one shared animation",
            build: || {
                let progress: Rc<dyn Animation<f64>> = Rc::new(ConstantAnimation::new(0.5));
                stage::left(
                    Row::new((
                        AnimatedIcon::shared(AnimatedIcons::CLOSE_MENU, Rc::clone(&progress))
                            .size(36.0),
                        AnimatedIcon::shared(AnimatedIcons::ARROW_MENU, progress).size(36.0),
                    ))
                    .spacing(16.0),
                )
            },
        },
        Story {
            name: "A symbol effect, played once at each press",
            build: || {
                stage::on_press("Bounce the animated icon", |presses| {
                    stage::left(
                        at(AnimatedIcons::ADD_EVENT, 0.0)
                            .symbol_effect(SymbolEffect::bounce().on_change(presses)),
                    )
                })
            },
        },
        Story {
            name: "Its paths drawn off and on in turn, at two speeds",
            build: || {
                stage::on_press("Draw off or on", |presses| {
                    stage::cases(
                        272.0,
                        &[
                            ("draw_off() and draw_on()", Speed::NORMAL),
                            (
                                ".speed(0.5)",
                                Speed::try_new(0.5).expect("BUG: 0.5 is a finite positive speed"),
                            ),
                        ],
                        |speed| drawn(presses, speed),
                    )
                })
            },
        },
    ],
};
