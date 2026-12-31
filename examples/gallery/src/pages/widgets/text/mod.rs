//! Text: runs and span trees, their ambient style, selection across texts, and editing.

use crate::page::{Family, Page};

mod animated_default_text_style;
mod default_selection_controls;
mod default_selection_style;
mod default_text_breaks;
mod default_text_limits;
mod default_text_style;
pub(in crate::pages::widgets) mod editable_text;
mod raw_text_field;
mod rich_text;
mod selection_area;
mod selection_container;
mod text;
mod text_anchor;
mod toolbar_items;
mod toolbar_pages;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Text",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &animated_default_text_style::PAGE,
    &default_selection_controls::PAGE,
    &default_selection_style::PAGE,
    &default_text_breaks::PAGE,
    &default_text_limits::PAGE,
    &default_text_style::PAGE,
    &editable_text::PAGE,
    &raw_text_field::PAGE,
    &rich_text::PAGE,
    &selection_area::PAGE,
    &selection_container::PAGE,
    &text::PAGE,
    &text_anchor::PAGE,
    &toolbar_items::PAGE,
    &toolbar_pages::PAGE,
];
