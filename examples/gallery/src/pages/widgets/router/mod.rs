//! Navigation as a typed stack of locations.

use crate::page::{Family, Page};

mod controls;
mod router;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Router",
    pages: PAGES,
};

const PAGES: &[&Page] = &[&router::PAGE, &controls::PAGE];
