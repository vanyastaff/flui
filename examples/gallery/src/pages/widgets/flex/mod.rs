//! Rows, columns and the children that share their main axis.

use crate::page::Page;

mod column;
mod expanded;
mod flexible;
mod row;
mod spacer;

pub(super) const PAGES: &[&Page] = &[
    &column::PAGE,
    &expanded::PAGE,
    &flexible::PAGE,
    &row::PAGE,
    &spacer::PAGE,
];
