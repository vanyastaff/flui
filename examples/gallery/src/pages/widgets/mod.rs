//! Pages of `flui::widgets`.

use crate::page::{Catalog, Section};

/// Declares the names of `flui::widgets` a page shows, as the page's `SHOWS`. Each is imported
/// from the catalog root into the page's file, so a name the catalog no longer exports does not
/// compile, and neither does a page whose code never uses a name it shows: the import would
/// be unused, which the crate denies.
macro_rules! shows {
    ($($name:ident),+ $(,)?) => {
        use flui::widgets::{$($name),+};

        /// The catalog names this page shows.
        const SHOWS: &[&str] = &[$(stringify!($name)),+];
    };
}

mod flex;
mod layout;
mod stack;
mod wrap;

/// The catalog's families, in the order the home lists them: one line a family.
pub(super) const SECTION: Section = Section {
    catalog: Catalog::Widgets,
    families: &[layout::FAMILY, flex::FAMILY, stack::FAMILY, wrap::FAMILY],
};
