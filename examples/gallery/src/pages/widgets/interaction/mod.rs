//! Widgets that take part in the handling of a pointer contact.

use crate::page::{Family, Page};

mod menu_anchor;
mod menu_bar;
mod tap_region;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Interaction",
    pages: PAGES,
};

const PAGES: &[&Page] = &[&menu_anchor::PAGE, &menu_bar::PAGE, &tap_region::PAGE];
