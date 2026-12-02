//! Pages of `flui::widgets`.

use crate::page::{Catalog, Family, Section};

/// The names of `flui::widgets` a page builds. Each is imported from the
/// catalog root, so a name the catalog no longer exports does not compile.
macro_rules! shows {
    ($($name:ident),+ $(,)?) => {{
        #[expect(unused_imports, reason = "each import only has to resolve")]
        const _: () = {
            use flui::widgets::{$($name as _),+};
        };
        &[$(stringify!($name)),+]
    }};
}

mod flex;
mod layout;
mod stack;
mod wrap;

pub(super) const SECTION: Section = Section {
    catalog: Catalog::Widgets,
    families: &[
        Family {
            title: "Layout",
            pages: layout::PAGES,
        },
        Family {
            title: "Flex",
            pages: flex::PAGES,
        },
        Family {
            title: "Stack",
            pages: stack::PAGES,
        },
        Family {
            title: "Wrap",
            pages: wrap::PAGES,
        },
    ],
};
