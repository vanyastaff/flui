use std::time::Duration;

use flui::prelude::*;
use flui::widgets::{CaretHandle, LongPressSelection, SelectionMenuPolicy};

use crate::page::{Page, Story};
use crate::pages::stage;
use crate::pages::widgets::text::selection_area::two_texts;

shows!(DefaultSelectionControls);

/// A configuration of the controls as code writes it.
type Controls = fn(DefaultSelectionControls) -> DefaultSelectionControls;

/// One setting each, over an area of two texts.
const SETTINGS: [(&str, Controls); 7] = [
    ("defaults", |controls| controls),
    (".caret_handle(CaretHandle::NEVER)", |controls| {
        controls.caret_handle(CaretHandle::NEVER)
    }),
    (
        ".caret_handle(CaretHandle::on_tap().hide_after(3 s))",
        |controls| controls.caret_handle(CaretHandle::on_tap().hide_after(Duration::from_secs(3))),
    ),
    (".long_press(LongPressSelection::Caret)", |controls| {
        controls.long_press(LongPressSelection::Caret)
    }),
    (".no_menu()", DefaultSelectionControls::no_menu),
    (".menu_policy(SelectionMenuPolicy::NEVER)", |controls| {
        controls.menu_policy(SelectionMenuPolicy::NEVER)
    }),
    (".no_magnifier()", DefaultSelectionControls::no_magnifier),
];

pub(super) const PAGE: Page = Page {
    slug: "default-selection-controls",
    title: "DefaultSelectionControls",
    summary: "Gives the selection areas and fields below it their handles, menu, magnifier and long-press rule.",
    shows: SHOWS,
    stories: &[Story {
        name: "One setting each over an area of two texts",
        build: || {
            stage::cases(400.0, &SETTINGS, |setting| {
                setting(DefaultSelectionControls::new(SelectionArea::new(
                    two_texts(),
                )))
                .boxed()
            })
        },
    }],
};
