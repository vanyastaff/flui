use flui::animation::ConstantAnimation;
use flui::material::AnimatedIcons;
use flui::prelude::*;
use flui::widgets::AnimatedIconData;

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
    ],
};
