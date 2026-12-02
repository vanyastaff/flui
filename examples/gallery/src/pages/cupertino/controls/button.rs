use flui::cupertino::{CupertinoButton, CupertinoButtonSize};
use flui::painting::styling::{BorderRadius, BorderRadiusExt};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

pub(super) const PAGE: Page = Page {
    slug: "cupertino-button",
    title: "CupertinoButton",
    summary: "An iOS-style button: plain, tinted or filled.",
    shows: shows![CupertinoButton],
    stories: &[
        Story {
            name: "Plain",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoButton::new(Text::new("Edit")).on_pressed(|_ctx| {}))
                    .boxed()
            },
        },
        Story {
            name: "Tinted",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoButton::tinted(Text::new("Add to list")).on_pressed(|_ctx| {}))
                    .boxed()
            },
        },
        Story {
            name: "Filled",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoButton::filled(Text::new("Continue")).on_pressed(|_ctx| {}))
                    .boxed()
            },
        },
        Story {
            name: "Disabled: no press handler",
            build: || {
                Align::new(Alignment::CENTER_LEFT)
                    .child(CupertinoButton::filled(Text::new("Nothing to continue")))
                    .boxed()
            },
        },
        Story {
            name: "Every size of each style",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        ("CupertinoButtonSize::Small", CupertinoButtonSize::Small),
                        ("CupertinoButtonSize::Medium", CupertinoButtonSize::Medium),
                        ("CupertinoButtonSize::Large", CupertinoButtonSize::Large),
                    ],
                    |size| {
                        Column::new((
                            stage::left(
                                CupertinoButton::new(Text::new("Edit"))
                                    .size_style(size)
                                    .on_pressed(|_ctx| {}),
                            ),
                            stage::left(
                                CupertinoButton::tinted(Text::new("Add to list"))
                                    .size_style(size)
                                    .on_pressed(|_ctx| {}),
                            ),
                            stage::left(
                                CupertinoButton::filled(Text::new("Continue"))
                                    .size_style(size)
                                    .on_pressed(|_ctx| {}),
                            ),
                        ))
                        .main_axis_size(MainAxisSize::Min)
                        .spacing(8.0)
                        .boxed()
                    },
                )
            },
        },
        Story {
            name: "Filled in other colors and corner radii",
            build: || {
                stage::cases(
                    232.0,
                    &[
                        (
                            "color(Color::rgb(52, 199, 89))",
                            (Color::rgb(52, 199, 89), 8.0),
                        ),
                        (
                            "color(Color::rgb(255, 59, 48))",
                            (Color::rgb(255, 59, 48), 8.0),
                        ),
                        (
                            "border_radius(BorderRadius::circular(0.0))",
                            (swatch::SUBJECT, 0.0),
                        ),
                        (
                            "border_radius(BorderRadius::circular(24.0))",
                            (swatch::SUBJECT, 24.0),
                        ),
                    ],
                    |(color, radius)| {
                        stage::left(
                            CupertinoButton::filled(Text::new("Continue"))
                                .color(color)
                                .border_radius(BorderRadius::circular(radius))
                                .on_pressed(|_ctx| {}),
                        )
                    },
                )
            },
        },
    ],
};
