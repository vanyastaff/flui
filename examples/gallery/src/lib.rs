//! The FLUI gallery: every widget of the three catalogs (`flui::widgets`,
//! `flui::material`, `flui::cupertino`) on a page of its own, each page a list
//! of stories, one per state or variant worth seeing (ADR-0409).
//!
//! A page is a [`Page`] constant in a file of its own under `pages/<catalog>/<family>/`,
//! listed by its family's `mod.rs`. Its `shows` names the catalog items the
//! page builds, through the catalog's `shows!` macro, which imports each name into the page's file
//! from the catalog root: a widget that is removed or renamed, or a shown name the page never uses, stops the
//! gallery from compiling. `tests/coverage.rs` holds the other direction:
//! every name a catalog root exports is shown by a page or classified in
//! `coverage.toml`.
//!
//! Adding a widget's page: [`docs/extending.md`](../../../docs/extending.md).

#![expect(
    clippy::module_inception,
    reason = "a page file is named after its widget, and a family of one widget has the same name (`stack/stack.rs`)"
)]
#![deny(
    unused_imports,
    reason = "a page imports each name it shows, and a name its code never uses is not shown"
)]

mod app;
mod page;
mod pages;

pub use app::{Gallery, GalleryRoute};
pub use page::{Catalog, Family, Page, Section, Story};
pub use pages::SECTIONS;
pub use pages::motion::{RUN, STOP};

/// Every page, in the order the home lists them.
pub fn pages() -> impl Iterator<Item = &'static Page> {
    SECTIONS
        .iter()
        .flat_map(|section| section.families)
        .flat_map(|family| family.pages.iter().copied())
}

/// The page a route's slug names.
pub fn page(slug: &str) -> Option<&'static Page> {
    pages().find(|page| page.slug == slug)
}
