//! Material buttons.

use crate::page::Page;

mod elevated_button;
mod filled_button;

pub(super) const PAGES: &[&Page] = &[&elevated_button::PAGE, &filled_button::PAGE];
