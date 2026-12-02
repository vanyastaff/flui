//! Children that flow into runs.

use crate::page::Page;

mod wrap;

pub(super) const PAGES: &[&Page] = &[&wrap::PAGE];
