//! Cupertino controls.

use crate::page::Page;

mod activity_indicator;
mod button;

pub(super) const PAGES: &[&Page] = &[&activity_indicator::PAGE, &button::PAGE];
