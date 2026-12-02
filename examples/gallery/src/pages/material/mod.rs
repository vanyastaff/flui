//! Pages of `flui::material`.

use crate::page::{Catalog, Section};

/// Declares the names of `flui::material` a page shows, as the page's `SHOWS`. Each is imported
/// from the catalog root into the page's file, so a name the catalog no longer exports does not
/// compile, and neither does a page whose code never uses a name it shows: the import would
/// be unused, which the crate denies.
macro_rules! shows {
    ($($name:ident),+ $(,)?) => {
        use flui::material::{$($name),+};

        /// The catalog names this page shows.
        const SHOWS: &[&str] = &[$(stringify!($name)),+];
    };
}

mod buttons;

/// The catalog's families, in the order the home lists them: one line a family.
pub(super) const SECTION: Section = Section {
    catalog: Catalog::Material,
    families: &[buttons::FAMILY],
};
