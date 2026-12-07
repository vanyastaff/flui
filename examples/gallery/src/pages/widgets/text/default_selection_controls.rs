use std::time::Duration;

use flui::prelude::*;
use flui::widgets::{
    CaretHandle, DotHandles, GestureCommand, LongPressSelection, PlainMagnifier,
    PlainSelectionMenu, SelectAllTextIntent, SelectionMenuPolicy,
};

use crate::page::{Page, Story};
use crate::pages::widgets::text::selection_area::two_texts;
use crate::pages::{stage, swatch};

shows!(DefaultSelectionControls);

/// A configuration of the controls as code writes it.
type Controls = fn(DefaultSelectionControls) -> DefaultSelectionControls;

/// One setting each, over an area of two texts.
const SETTINGS: [(&str, Controls); 13] = [
    ("defaults", |controls| controls),
    (".handles(DotHandles::new(..))", |controls| {
        controls.handles(DotHandles::new(swatch::OTHER))
    }),
    (".caret_handle(CaretHandle::NEVER)", |controls| {
        controls.caret_handle(CaretHandle::NEVER)
    }),
    (
        ".caret_handle(CaretHandle::on_tap().hide_after(3 s))",
        |controls| controls.caret_handle(CaretHandle::on_tap().hide_after(Duration::from_secs(3))),
    ),
    (".long_press(LongPressSelection::Word)", |controls| {
        controls.long_press(LongPressSelection::Word)
    }),
    (".long_press(LongPressSelection::Caret)", |controls| {
        controls.long_press(LongPressSelection::Caret)
    }),
    (".menu(PlainSelectionMenu)", |controls| {
        controls.menu(PlainSelectionMenu)
    }),
    (".no_menu()", DefaultSelectionControls::no_menu),
    (".menu_policy(SelectionMenuPolicy::NEVER)", |controls| {
        controls.menu_policy(SelectionMenuPolicy::NEVER)
    }),
    (".menu_policy(SelectionMenuPolicy::ALWAYS)", |controls| {
        controls.menu_policy(SelectionMenuPolicy::ALWAYS)
    }),
    (".magnifier(PlainMagnifier::rounded())", |controls| {
        controls.magnifier(PlainMagnifier::rounded())
    }),
    (".no_magnifier()", DefaultSelectionControls::no_magnifier),
    (".command(GestureCommand::new(..))", |controls| {
        controls.command(GestureCommand::new(
            "Select everything",
            SelectAllTextIntent,
        ))
    }),
];

pub(super) const PAGE: Page = Page {
    slug: "default-selection-controls",
    title: "DefaultSelectionControls",
    summary: "Gives the selection areas and fields below it their handles, menu, magnifier, long-press rule and commands.",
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
