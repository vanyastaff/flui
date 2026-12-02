//! Cupertino controls.

use crate::page::{Family, Page};

mod activity_indicator;
mod button;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Controls",
    pages: PAGES,
};

const PAGES: &[&Page] = &[&activity_indicator::PAGE, &button::PAGE];
