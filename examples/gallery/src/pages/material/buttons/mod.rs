//! Material buttons.

use crate::page::{Family, Page};

mod elevated_button;
mod filled_button;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Buttons",
    pages: PAGES,
};

const PAGES: &[&Page] = &[&elevated_button::PAGE, &filled_button::PAGE];
