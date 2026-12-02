//! Pages of `flui::cupertino`.

use crate::page::{Catalog, Section};

/// Declares the names of `flui::cupertino` a page shows, as the page's `SHOWS`. Each is imported
/// from the catalog root into the page's file, so a name the catalog no longer exports does not
/// compile, and neither does a page whose code never uses a name it shows: the import would
/// be unused, which the crate denies.
macro_rules! shows {
    ($($name:ident),+ $(,)?) => {
        use flui::cupertino::{$($name),+};

        /// The catalog names this page shows.
        const SHOWS: $crate::page::Shows =
            $crate::page::Shows::imported(&[$(stringify!($name)),+]);
    };
}

mod controls;

/// The catalog's families, in the order the home lists them: by name, one line a family, so that
/// two changes that each add a family merge.
#[rustfmt::skip]
pub(super) const SECTION: Section = Section {
    catalog: Catalog::Cupertino,
    families: &[
        controls::FAMILY,
    ],
};
