//! Pages of `flui::cupertino`.

use crate::page::{Catalog, Family, Section};

/// The names of `flui::cupertino` a page builds. Each is imported from the
/// catalog root, so a name the catalog no longer exports does not compile.
macro_rules! shows {
    ($($name:ident),+ $(,)?) => {{
        #[expect(unused_imports, reason = "each import only has to resolve")]
        const _: () = {
            use flui::cupertino::{$($name as _),+};
        };
        &[$(stringify!($name)),+]
    }};
}

mod controls;

pub(super) const SECTION: Section = Section {
    catalog: Catalog::Cupertino,
    families: &[Family {
        title: "Controls",
        pages: controls::PAGES,
    }],
};
