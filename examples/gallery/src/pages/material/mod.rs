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
        const SHOWS: $crate::page::Shows =
            $crate::page::Shows::imported(&[$(stringify!($name)),+]);
    };
}

mod buttons;
mod data_table;
mod tooltip;

/// The catalog's families, in the order the home lists them: by name, one line a family, so that
/// two changes that each add a family merge.
#[rustfmt::skip]
pub(super) const SECTION: Section = Section {
    catalog: Catalog::Material,
    families: &[
        buttons::FAMILY,
        data_table::FAMILY,
        tooltip::FAMILY,
    ],
};
