//! Rows, columns and the children that share their main axis.

use crate::page::Page;

mod column;
mod row;

pub(super) const PAGES: &[&Page] = &[&column::PAGE, &row::PAGE];
