//! Children that flow into runs.

use crate::page::{Family, Page};

mod wrap;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Wrap",
    pages: PAGES,
};

const PAGES: &[&Page] = &[&wrap::PAGE];
