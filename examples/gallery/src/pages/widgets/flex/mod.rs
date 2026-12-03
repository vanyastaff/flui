//! Rows, columns and the children that share their main axis.

use crate::page::{Family, Page};

mod column;
mod expanded;
mod flex;
mod flexible;
mod row;
mod spacer;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Flex",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &column::PAGE,
    &expanded::PAGE,
    &flex::PAGE,
    &flexible::PAGE,
    &row::PAGE,
    &spacer::PAGE,
];
