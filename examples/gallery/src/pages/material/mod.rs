//! Pages of `flui::material`.

use crate::page::{Catalog, Family, Section};

/// The names of `flui::material` a page builds. Each is imported from the
/// catalog root, so a name the catalog no longer exports does not compile.
macro_rules! shows {
    ($($name:ident),+ $(,)?) => {{
        #[expect(unused_imports, reason = "each import only has to resolve")]
        const _: () = {
            use flui::material::{$($name as _),+};
        };
        &[$(stringify!($name)),+]
    }};
}

mod buttons;

pub(super) const SECTION: Section = Section {
    catalog: Catalog::Material,
    families: &[Family {
        title: "Buttons",
        pages: buttons::PAGES,
    }],
};
