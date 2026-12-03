//! Stacks and the children placed in them.

use crate::page::{Family, Page};

mod directional_positioned;
mod indexed_stack;
mod positioned;
mod stack;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Stack",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &directional_positioned::PAGE,
    &indexed_stack::PAGE,
    &positioned::PAGE,
    &stack::PAGE,
];
