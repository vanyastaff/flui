//! Widgets that take part in the handling of a pointer contact.

use crate::page::{Family, Page};

mod menu_anchor;
mod menu_bar;
mod press_feedback_mode;
mod raw_tooltip;
mod tap_region;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Interaction",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &menu_anchor::PAGE,
    &menu_bar::PAGE,
    &press_feedback_mode::PAGE,
    &raw_tooltip::PAGE,
    &tap_region::PAGE,
];
