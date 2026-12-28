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
        const SHOWS: $crate::page::Shows =
            $crate::page::Shows::imported(&[$(stringify!($name)),+]);
    };
}

mod app;
mod clip;
mod flex;
mod icon;
mod image;
mod interaction;
mod layout;
mod paint;
mod router;
mod scroll;
mod stack;
mod text;
mod wrap;

/// The catalog's families, in the order the home lists them: by name, one line a family, so that
/// two changes that each add a family merge.
#[rustfmt::skip]
pub(super) const SECTION: Section = Section {
    catalog: Catalog::Widgets,
    families: &[
        app::FAMILY,
        clip::FAMILY,
        flex::FAMILY,
        icon::FAMILY,
        image::FAMILY,
        interaction::FAMILY,
        layout::FAMILY,
        paint::FAMILY,
        router::FAMILY,
        scroll::FAMILY,
        stack::FAMILY,
        text::FAMILY,
        wrap::FAMILY,
    ],
};
