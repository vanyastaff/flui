//! Images: decoded pictures and the textures a platform source writes.

use crate::page::{Family, Page};

mod image;
mod texture;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Image",
    pages: PAGES,
};

const PAGES: &[&Page] = &[&image::PAGE, &texture::PAGE];
