//! Icons: glyphs of an icon font, their theme, and icons that turn into others.

use crate::page::{Family, Page};

mod animated_icon;
mod icon;
mod icon_theme;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Icon",
    pages: PAGES,
};

const PAGES: &[&Page] = &[&animated_icon::PAGE, &icon::PAGE, &icon_theme::PAGE];
