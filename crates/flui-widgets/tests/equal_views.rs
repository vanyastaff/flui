//! A derived view that is `PartialEq` is not built again when its parent hands it an equal
//! view (ADR-0412), as an application sees it: the build counts of two rows under a root that
//! is replaced.

use std::cell::Cell;
use std::rc::Rc;

use flui_testing::scenario::Tester;
use flui_testing::widgets::SharedSignal;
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

/// A row that is `PartialEq` over a cell it shares, and so declines the comparison.
#[derive(Clone, PartialEq, StatelessView)]
#[view(always_rebuild)]
struct Declined {
    builds: Rc<Cell<u32>>,
}

impl StatelessView for Declined {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        Text::new("declined")
    }
}

#[test]
fn a_row_marked_always_rebuild_is_built_again_though_it_compares_equal() {
    let builds = Rc::new(Cell::new(0));
    let page = || {
        Column::new((
            Declined {
                builds: Rc::clone(&builds),
            },
            Text::new("beside it"),
        ))
    };
    let mut t = Tester::mount(page());
    t.replace_root(page());
    assert_eq!(builds.get(), 2, "the equal row was taken and built again");
    t.finish();
}

/// A row whose `PartialEq` compares its label and not its note, and that builds again when
/// `poke` is written.
#[derive(Clone, StatefulView)]
struct Noted {
    label: &'static str,
    note: &'static str,
    poke: SharedSignal<u32>,
    builds: Rc<Cell<u32>>,
}

impl PartialEq for Noted {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label
    }
}

struct NotedState {
    poke: SharedSignal<u32>,
}

impl StatefulView for Noted {
    type State = NotedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        NotedState {
            poke: self.poke.clone(),
        }
    }
}

impl ViewState<Noted> for NotedState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.poke.bind(ctx);
    }

    fn build(&self, view: &Noted, ctx: &dyn BuildContext) -> impl IntoView {
        let _ = self.poke.get(ctx);
        view.builds.set(view.builds.get() + 1);
        Text::new(view.note)
    }
}

/// An element that skips an equal view still takes it: when the element next builds for a
/// reason of its own, it builds from the view it was last offered, so a field the comparison
/// leaves out is the latest one.
#[test]
fn a_skipped_row_builds_next_from_the_view_it_was_last_offered() {
    use flui_testing::scenario::{find, matcher};

    let poke = SharedSignal::new(0);
    let builds = Rc::new(Cell::new(0));
    let page = |note: &'static str| {
        Column::new((
            Noted {
                label: "row",
                note,
                poke: poke.clone(),
                builds: Rc::clone(&builds),
            },
            Text::new("beside it"),
        ))
    };
    let mut t = Tester::mount(page("first"));
    t.replace_root(page("second"));
    assert_eq!(builds.get(), 1, "the equal row is not built again");
    t.expect(&find::text("first"), matcher::exists());

    poke.set(1);
    t.pump();
    assert_eq!(builds.get(), 2);
    t.expect(&find::text("second"), matcher::exists());
    t.finish();
}
