//! A derived view that is `PartialEq` is not built again when its parent hands it an equal
//! view (ADR-0412), as an application sees it: the build counts of two rows under a root that
//! is replaced.

use std::cell::Cell;
use std::rc::Rc;

use flui_testing::scenario::Tester;
use flui_view::prelude::*;
use flui_widgets::{Column, Text};

/// A row whose type is `PartialEq`. Its counter is one allocation shared by every row a test
/// builds, so two rows with one label compare equal.
#[derive(Clone, PartialEq, StatelessView)]
struct Compared {
    label: &'static str,
    builds: Rc<Cell<u32>>,
}

impl StatelessView for Compared {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        Text::new(self.label)
    }
}

/// The same row without `PartialEq`.
#[derive(Clone, StatelessView)]
struct Opaque {
    label: &'static str,
    builds: Rc<Cell<u32>>,
}

impl StatelessView for Opaque {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        Text::new(self.label)
    }
}

#[test]
fn a_parent_that_rebuilds_builds_again_only_the_rows_that_changed_or_cannot_compare() {
    let compared = Rc::new(Cell::new(0));
    let opaque = Rc::new(Cell::new(0));
    let page = |label: &'static str| {
        Column::new((
            Compared {
                label,
                builds: Rc::clone(&compared),
            },
            Opaque {
                label: "opaque",
                builds: Rc::clone(&opaque),
            },
        ))
    };
    let mut t = Tester::mount(page("a"));
    assert_eq!((compared.get(), opaque.get()), (1, 1));

    t.replace_root(page("a"));
    assert_eq!(
        (compared.get(), opaque.get()),
        (1, 2),
        "an equal row keeps its build; a row nothing compares is built again"
    );

    t.replace_root(page("b"));
    assert_eq!(
        (compared.get(), opaque.get()),
        (2, 3),
        "a row that differs is built again"
    );
    t.expect(
        &flui_testing::scenario::find::text("b"),
        flui_testing::scenario::matcher::exists(),
    );
    t.finish();
}
